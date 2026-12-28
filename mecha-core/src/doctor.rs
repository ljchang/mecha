//! `mecha doctor` — every store's distress, read in one pass.
//!
//! The incident this exists to end: a revoked OAuth token killed the
//! scheduling pipeline for three days, and every component recorded its
//! trouble correctly *in its own store* — an `auth_error.json` marker beside
//! the credentials, outbox items pending with a release error, frontdoor
//! requests parked in `awaiting_me`, trigger-ledger rows — while the operator
//! learned nothing, because nothing reads **across** the stores. Doctor is
//! that read.
//!
//! Two rules carry the design:
//!
//! - **Doctor is an observer, never load-bearing.** No network, no model, no
//!   tokens — and no writes: the stores are read directly rather than through
//!   the store constructors, because those create and re-chmod their
//!   directories on open, and an examination that heals the permissions it
//!   was about to report is measuring itself. Every check is individually
//!   best-effort: an unreadable or unparseable store is itself a finding
//!   ("store unreadable: <why>"), never a crash, and one check's failure
//!   never stops the others.
//! - **Fixes go through existing commands only.** A [`Remedy`] is an argv —
//!   `mecha-mail auth personal --provider google`, `mecha outbox review` —
//!   never a direct mutation of a store. In particular doctor never releases
//!   an outbox draft: the remedy for stuck drafts is opening the review
//!   surface, full stop.
//!
//! The checks are pure functions over injected store roots and an injected
//! `now`, which is what makes "a 49-hour-old pending draft" a unit test
//! instead of a two-day wait.

mod github;
mod mail_rules;
pub use github::{check_github, check_github_never_ran};
pub use mail_rules::{check_mail_rule_shell, check_mail_rules, check_mail_rules_timer};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// How bad a finding is. Declared broken-first so the derived order is the
/// display order: what is broken outranks what merely wants attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Something is failing right now — a dead login, a release that errored.
    Broken,
    /// Nothing is failing, but something has sat unresolved long enough that
    /// silence is the more likely explanation than intent.
    Attention,
}

impl Severity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Severity::Broken => "broken",
            Severity::Attention => "attention",
        }
    }
}

/// A proposed fix: an existing command, never a store mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remedy {
    /// One line saying what running it does — and, where ordering matters,
    /// what to do first.
    pub description: String,
    /// The command as an argv, ready to spawn. Never empty.
    pub argv: Vec<String>,
    /// Whether the command needs the real terminal — an OAuth flow, an
    /// `$EDITOR` — and must therefore inherit stdin and the screen rather
    /// than being run with its output captured.
    pub needs_terminal: bool,
}

/// One observation: which component, how bad, what, and the way out if one
/// is known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub component: String,
    pub severity: Severity,
    pub summary: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<Remedy>,
}

impl Finding {
    /// The observer rule made a constructor: a store doctor cannot read is a
    /// finding about that store, never an error that stops the other checks.
    fn unreadable(component: &str, what: &str, why: impl std::fmt::Display) -> Finding {
        Finding {
            component: component.to_string(),
            severity: Severity::Attention,
            summary: format!("store unreadable: {what}"),
            detail: why.to_string(),
            remedy: None,
        }
    }
}

/// A busy unread bell can remain over the cut size. Say how large it
/// actually is and whether its count can be trusted, without opening a writer.
fn check_notifications(home: &Path) -> Vec<Finding> {
    use crate::notification::{NotificationStore, CUT_BYTES};
    let store = NotificationStore::at(NotificationStore::root_under(home));
    let path = store.log_path();
    let failed = |why: String| {
        Finding::unreadable(
            "notifications",
            "the notification log",
            format!("{}: {why}", path.display()),
        )
    };
    let size = match path.metadata() {
        Ok(meta) => meta.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return vec![],
        Err(e) => return vec![failed(e.to_string())],
    };
    let listing = match store.list(0) {
        Ok(l) => l,
        Err(e) => return vec![failed(format!("{e:#}"))],
    };
    let mut out = vec![];
    if listing.unreadable > 0 {
        out.push(failed(format!(
            "{} unreadable lines in {size} bytes. The unread count is a lower bound.",
            listing.unreadable
        )));
    }
    if size >= CUT_BYTES {
        out.push(Finding {
            component: "notifications".into(),
            severity: Severity::Attention,
            summary: format!("notification log holds {size} bytes"),
            detail: format!("History is trimmed at {CUT_BYTES} bytes. Unread alerts are kept ({} visible in the log).", listing.unread),
            remedy: None,
        });
    }
    out
}

/// The halves of the scheduler's sweep, and what stops while one fails.
pub const SWEEP_HALVES: [(&str, &str); 2] = [
    (
        "someday",
        "idle tasks have not moved to Someday, and older tasks are not being read",
    ),
    (
        "starts",
        "mecha has not been able to start tasks on its own",
    ),
];

/// Where a half of the sweep leaves why it failed, until it works.
pub fn sweep_failure(home: &Path, half: &str) -> PathBuf {
    home.join(format!("{half}-failed.json"))
}

/// The scheduler starts the sweep detached, so a store it cannot read would
/// stop it for good with nobody told.
pub fn check_sweep(home: &Path) -> Vec<Finding> {
    let mut findings = vec![];
    for (half, stopped) in SWEEP_HALVES {
        let path = sweep_failure(home, half);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => format!("{}: {e}", path.display()),
        };
        let said = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
        findings.push(Finding {
            component: "tasks".into(),
            severity: Severity::Attention,
            summary: format!(
                "{stopped}, since {}",
                said["since"].as_str().unwrap_or("an unknown time")
            ),
            detail: said["why"].as_str().unwrap_or(&text).to_string(),
            remedy: (half == "someday").then(|| Remedy {
                description: "try the move again without changing anything, and see what stops it"
                    .into(),
                argv: ["mecha", "tasks", "sweep", "--dry-run"]
                    .map(Into::into)
                    .into(),
                needs_terminal: false,
            }),
        });
    }
    findings
}

/// The corrections file (`attempts`): one that cannot be read hands nothing
/// to any run and says so nowhere else, and a line that cannot be read is a
/// verdict or an attempt silently missing. A file that is not there is the
/// ordinary state of a home that never switched the feature on.
pub fn check_corrections(home: &Path) -> Vec<Finding> {
    let store = crate::attempts::Store::in_home(home);
    match store.load() {
        Err(e) => vec![Finding::unreadable(
            "corrections",
            "the corrections file",
            format!("{e:#}"),
        )],
        Ok(kept) if kept.unreadable > 0 => vec![Finding {
            component: "corrections".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} line(s) of the corrections file could not be read",
                kept.unreadable
            ),
            detail: format!(
                "{}: each is an attempt, a verdict or a hand-over that no run will be told \
                 about. A line written by a newer build reads this way too.",
                store.path().display()
            ),
            remedy: None,
        }],
        Ok(_) => Vec::new(),
    }
}

/// Work agreed beside a mail thread, whose record cannot be used. A draft
/// that may belong to one is not released while this stands.
pub fn check_work_briefs(home: &Path) -> Vec<Finding> {
    match crate::work_brief::Store::in_home(home).unreadable() {
        Ok(paths) => paths
            .into_iter()
            .map(|(p, why)| {
                Finding::unreadable(
                    "work-briefs",
                    "work item",
                    format!("{}: {why}", p.display()),
                )
            })
            .collect(),
        Err(e) => vec![Finding::unreadable("work-briefs", "work items", e)],
    }
}

/// The mail events log (`mail_events`): a file that cannot be read, or a
/// line that cannot, is an arrival or a reply missing from every time
/// read off it later, and the log cannot be rebuilt. A file that is not
/// there is a home that has classified no mail yet.
pub fn check_mail_events(home: &Path) -> Vec<Finding> {
    let store = crate::mail_events::Store::in_home(home);
    match store.load() {
        Err(e) => vec![Finding::unreadable(
            "mail-events",
            "the mail events log",
            format!("{e:#}"),
        )],
        Ok(kept) if kept.unreadable > 0 => vec![Finding {
            component: "mail-events".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} line(s) of the mail events log could not be read",
                kept.unreadable
            ),
            detail: format!(
                "{}: counts exclude these events. {} request or answer line(s) missing an account.",
                store.path().display(),
                kept.missing_account
            ),
            remedy: None,
        }],
        Ok(_) => Vec::new(),
    }
}

/// The image-learning store (`IMAGE-LEARNING-DESIGN.md` §5): whether it
/// reads whole, and what of it cannot be scored — a pin the budget refused,
/// and a pinned picture gone since. Neither is ever a neutral, so each is
/// said. No store is no verdicts yet, and no finding.
pub fn check_image_learning(home: &Path) -> Vec<Finding> {
    let store = crate::imagelearn::Store::in_home(home);
    // No guard on the directory: `standing` answers an absent store with
    // zeros, and one that cannot be read is a finding, never silence.
    let s = match store.standing() {
        Ok(s) => s,
        Err(e) => {
            return vec![Finding::unreadable(
                "image_learning",
                "the image-learning store",
                format!("{e:#}"),
            )]
        }
    };
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let mut out = Vec::new();
    if s.unreadable > 0 {
        out.push(Finding {
            component: "image_learning".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} line{} of the image verdicts could not be read",
                s.unreadable,
                plural(s.unreadable)
            ),
            detail: format!(
                "{}: each is a verdict nothing will learn from. A line written by a newer \
                 build reads this way too.",
                store.events_path().display()
            ),
            remedy: None,
        });
    }
    if s.refused > 0 {
        out.push(Finding {
            component: "image_learning".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} verdicted picture{} not kept: the pin budget was full",
                s.refused,
                plural(s.refused)
            ),
            detail: format!(
                "The pinned pictures hold {} MiB. A verdict whose picture was not kept cannot \
                 be scored; nothing already kept is ever evicted to make room. Raise \
                 pin_budget_mb in [image_learning] of ~/.mecha/config.toml to keep the \
                 pictures verdicted from now on. One refused then stays unscorable until you \
                 give a verdict on that picture again.",
                s.bytes / (1024 * 1024)
            ),
            remedy: None,
        });
    }
    if s.missing > 0 {
        out.push(Finding {
            component: "image_learning".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} pinned picture{} gone from the image-learning store",
                s.missing,
                plural(s.missing)
            ),
            detail: format!(
                "{}: a verdict whose picture is gone cannot be scored. Nothing in mecha \
                 removes a pin a verdict still names; a thumb you took back gave its picture \
                 up and is not counted.",
                store.dir().join(crate::imagelearn::BLOBS).display()
            ),
            remedy: None,
        });
    }
    out
}

/// The embedder's record (`embedder.choice`): whether this build can use
/// it, and whether image learning is switched on over a server that could
/// load its model's picture half and does not (`embedder::pictures_wanted`,
/// handed in by the caller, who has the config; `None` where the config did
/// not load, which is not "off": the record is still read, and nothing is
/// said about a switch nobody could read).
///
/// `mecha features enable` keeps the switch and the record in step
/// (`embedder::follow_image_learning`), and three ways lead here all the
/// same: the projector was not downloaded when the switch went on (declined,
/// or no terminal to ask at), the record is not as this mecha writes it and
/// was left alone, or the switch was edited into `config.toml`, which goes
/// through no command. One command repairs all three, and the owner who
/// declined the download is told so until they take it or switch image
/// learning off: the ruling is that the two agree.
///
/// A machine with no record, or one serving a model with no picture half,
/// is not a finding yet: nothing embeds a picture until the learning step
/// that does, and the way out is a change of model, which re-embeds every
/// store and is a decision, not a repair. That step makes both a finding.
pub fn check_embedder(home: &Path, pictures_wanted: Option<bool>) -> Vec<Finding> {
    let choice = match crate::embedder::read_choice(home) {
        Ok(Some(c)) => c,
        Ok(None) => return Vec::new(),
        // Whatever the switch says: the launcher refuses this record too,
        // so nothing on the machine is embedding. No remedy, since which
        // model to serve is the owner's to choose; the error names the
        // command.
        Err(e) => {
            return vec![Finding {
                component: "embeddings".to_string(),
                severity: Severity::Broken,
                summary: "the embedder's record cannot be used".to_string(),
                detail: format!("{e:#}"),
                remedy: None,
            }]
        }
    };
    if pictures_wanted != Some(true) || choice.pictures {
        return Vec::new();
    }
    let Some(e) = crate::embedder::entry(&choice.id).filter(|e| e.projector.is_some()) else {
        return Vec::new();
    };
    vec![Finding {
        component: "embeddings".to_string(),
        severity: Severity::Attention,
        summary: "image learning is on, and the embeddings server loads no picture half"
            .to_string(),
        detail: format!(
            "{} records {} without its projector, so the server refuses a picture. Either the \
             projector was not downloaded when image learning was switched on, or the record \
             is not as this mecha writes it and was left alone, or the switch was edited into \
             config.toml by hand. Switching image learning off clears this too.",
            crate::embedder::record_path(home).display(),
            e.id
        ),
        remedy: Some(Remedy {
            description: format!(
                "record {}'s picture half and restart the embeddings server (fetches the \
                 projector first if it is not downloaded)",
                e.id
            ),
            argv: vec![
                "mecha".to_string(),
                "embedder".to_string(),
                "use".to_string(),
                e.id.to_string(),
            ],
            needs_terminal: false,
        }),
    }]
}

/// A pending draft older than this with no error has most likely been
/// forgotten rather than deliberately parked — unless the owner's charter
/// says otherwise; see [`Patience`].
const STUCK_DRAFT_AFTER: chrono::Duration = chrono::Duration::hours(48);

/// A frontdoor request waiting on the user for longer than this is the
/// stranger-facing silence the front door exists to prevent.
const STALE_REQUEST_AFTER: chrono::Duration = chrono::Duration::hours(72);

/// How long a store check waits before it calls an item stuck — the
/// harness's constant, or **the owner's own number** where a charter line
/// carries a sensor on that store (`docs/GOAL-SYSTEM-DESIGN.md` §11.1: "where
/// a line names a setpoint, the doctor reports against the owner's number").
/// The finding then names the line, so the owner reads *which priority* the
/// store is failing rather than a threshold nobody chose.
///
/// **One definition, two readers**: the doctor's store checks and
/// per-commitment guilt (`guilt::read_commitments`, S7), whose patience is
/// exactly this — the line watching the store where there is one, else the
/// constant — so a draft the doctor calls stuck is a draft that carries
/// guilt, and the two cannot disagree about how long is too long.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Patience {
    pub(crate) after: chrono::Duration,
    /// As printed — `48h`, or the setpoint in the owner's own spelling.
    pub(crate) text: String,
    /// The charter line the number came from, when it is the owner's.
    pub(crate) line: Option<String>,
}

impl Patience {
    /// The patience for the store an age kind watches: the owner's setpoint
    /// where a line carries that kind, else the harness constant for the
    /// store. `None` for a kind that is not an age — a count or a rate has
    /// no "how long is too long" to fall back to.
    pub(crate) fn for_store(
        charter: Option<&crate::charter::Charter>,
        kind: crate::charter::SensorKind,
    ) -> Option<Patience> {
        use crate::charter::SensorKind;
        let (fallback, text) = match kind {
            SensorKind::OutboxAge => (STUCK_DRAFT_AFTER, "48h"),
            SensorKind::QuestionLatency => (UNANSWERED_QUESTION_AFTER, "24h"),
            SensorKind::RequestClosure => (STALE_REQUEST_AFTER, "72h"),
            SensorKind::OutboxWaiting | SensorKind::InterventionRate => return None,
        };
        Some(Patience::for_kind(charter, kind, fallback, text))
    }

    /// The owner's setpoint for `kind`, or the harness's `fallback`.
    ///
    /// A setpoint the charter typed as anything but a duration cannot reach
    /// here — `SensorKind::unit` fixes it — so the fallback arm on a
    /// non-duration is unreachable rather than a silent default.
    fn for_kind(
        charter: Option<&crate::charter::Charter>,
        kind: crate::charter::SensorKind,
        fallback: chrono::Duration,
        fallback_text: &str,
    ) -> Patience {
        if let Some(line) = charter.and_then(|c| c.line_for_sensor(&[kind])) {
            if let Some(sensor) = &line.sensor {
                if let crate::charter::Setpoint::Duration(d) = sensor.setpoint {
                    if let Ok(after) = chrono::Duration::from_std(d) {
                        return Patience {
                            after,
                            text: sensor.setpoint_text.clone(),
                            line: Some(line.id.clone()),
                        };
                    }
                }
            }
        }
        Patience {
            after: fallback,
            text: fallback_text.to_string(),
            line: None,
        }
    }

    /// `48h`, or ``24h (charter line `answer-what-waits-on-me`)``.
    fn describe(&self) -> String {
        match &self.line {
            Some(id) => format!("{} (charter line `{id}`)", self.text),
            None => self.text.clone(),
        }
    }
}

/// The owner's setpoint for `kind`, with the line that carries it — for the
/// kinds whose reading is a count or a rate rather than an age, which the
/// walkers compare against directly.
fn owner_setpoint(
    charter: Option<&crate::charter::Charter>,
    kind: crate::charter::SensorKind,
) -> Option<(crate::charter::Setpoint, String, String)> {
    let line = charter?.line_for_sensor(&[kind])?;
    let sensor = line.sensor.as_ref()?;
    Some((
        sensor.setpoint,
        sensor.setpoint_text.clone(),
        line.id.clone(),
    ))
}

/// An image server that said it cannot segment
/// (`imagegen::Segmenting`): the picture tool asks before a picture it
/// would count or mask and, told no, draws without, so every picture comes
/// out and none says what it went without. Read from the record the tool
/// keeps, never from the server: the answer is as old as the last picture
/// that asked, and its age is said. A server other than `server`, the one
/// `[image]` names now, is not reported; one that has never answered is not
/// a finding, since nothing has asked it.
///
/// What mends it is said by which answer it gave: a ComfyUI with no SAM 3
/// node is too old a ComfyUI, and one with the node and no checkpoint is a
/// file or a folder. No remedy either way: a server's version and where it
/// reads its checkpoints from are its own, and no mecha command writes
/// them for a server mecha did not install.
pub fn check_image_segmentation(home: &Path, server: &str, now: DateTime<Utc>) -> Vec<Finding> {
    let all = match crate::imagegen::read_segmenting(&crate::imagegen::segment_record(home)) {
        Ok(all) => all,
        Err(e) => {
            return vec![Finding::unreadable(
                "image",
                "the image server's segmentation record",
                e,
            )]
        }
    };
    let Some(said) = all.get(server).filter(|s| !s.can) else {
        return Vec::new();
    };
    // By the answer: the checkpoint's folder is no help to a ComfyUI that
    // has no node to load it with. A reason this build does not know (the
    // record is a file, and another build may have written it) gets no
    // advice: none is better than the wrong one said plainly.
    let mend = if said.why == crate::imagegen::SEGMENT_NO_NODE {
        " The server's ComfyUI must have the `SAM3_Detect` node, which ships with ComfyUI \
         itself in the releases that have SAM 3: this one predates it and needs updating."
            .to_string()
    } else if said.why == crate::imagegen::SEGMENT_NO_MODEL {
        format!(
            " The server must list `{}` among its checkpoints, from a folder it reads.",
            crate::imagegen::SEGMENT_MODEL
        )
    } else {
        String::new()
    };
    vec![Finding {
        component: "image".to_string(),
        severity: Severity::Attention,
        summary: "the image server cannot segment, so no picture is counted for extra people"
            .to_string(),
        detail: format!(
            "{server} first said so {}: {}. Until it can, a picture's people are not counted \
             or drawn again when there are too many, and a mask asked for by words is not \
             made.{mend} A picture that would be counted, or a mask asked for by words, \
             asks again, and this clears when the answer changes.",
            render_age(now, &said.since),
            said.why,
        ),
        remedy: None,
    }]
}

/// The owner's LoRA registry (`loras`, `docs/LORA-DESIGN.md` §3): every
/// way an entry is left out, said, so a refused LoRA is never a silently
/// refused one. A picture or clip the owner expects to carry one would
/// otherwise just look worse. Not a store under the home alone, so not in
/// [`examine`]: the caller hands in `[image]` and `[video]`, whose folder
/// keys decide where each file is looked for. A family whose server is not
/// configured is not checked: nothing there expects a LoRA. A store-and-stat
/// read plus each file's header, never the network.
pub fn check_loras(
    home: &Path,
    image: Option<&crate::imagegen::ImageConfig>,
    video: Option<&crate::videogen::VideoConfig>,
) -> Vec<Finding> {
    use crate::loras::{Family, Folders, Loaded, Source, Status};
    let finding = |severity, summary: String, detail: String| Finding {
        component: "loras".to_string(),
        severity,
        summary,
        detail,
        remedy: None,
    };
    let legacy = video.and_then(|v| v.loras.as_deref());
    let folders = Folders::of(home, image, video);
    let loaded = Loaded::read(home, legacy, &folders);
    let mut out = Vec::new();
    let shared = home.join(crate::loras::FILE);
    if let Some(old) = &loaded.ignored {
        out.push(finding(
            Severity::Attention,
            "the old clip LoRA file is ignored".into(),
            format!(
                "{} exists, so it is the registry, and the file `[video] loras` names ({}) is not read. Move any entry still only there, then remove the key.",
                shared.display(),
                old.display()
            ),
        ));
    }
    if let Source::Legacy(old) = &loaded.source {
        out.push(finding(
            Severity::Attention,
            "the LoRA registry has moved".into(),
            format!(
                "{} is read for this release only, its entries as `model = \"h3\"`. Move them to {}, adding that line to each, and remove `[video] loras`.",
                old.display(),
                shared.display()
            ),
        ));
    }
    if let Some(why) = &loaded.unreadable {
        let path = match &loaded.source {
            Source::Shared(p) | Source::Legacy(p) => p.display().to_string(),
            Source::None => String::new(),
        };
        out.push(finding(
            Severity::Broken,
            "the LoRA registry does not read".into(),
            format!("{path}: {why}. No picture or clip carries a LoRA until it reads."),
        ));
    }
    if !loaded.skipped.is_empty() {
        out.push(finding(
            Severity::Attention,
            format!(
                "{} LoRA {} not read",
                loaded.skipped.len(),
                if loaded.skipped.len() == 1 {
                    "entry was"
                } else {
                    "entries were"
                }
            ),
            loaded.skipped.join("\n"),
        ));
    }
    for family in Family::ALL {
        let configured = match family {
            Family::QwenImage => image.is_some(),
            Family::H3 => video.is_some(),
        };
        if !configured {
            continue;
        }
        let of: Vec<_> = loaded
            .entries
            .iter()
            .filter(|(e, _)| e.model == family)
            .collect();
        let unset = of.iter().filter(|(_, st)| *st == Status::NoFolder).count();
        if unset > 0 {
            out.push(finding(
                Severity::Broken,
                format!("{} is not set", family.dir_key()),
                format!(
                    "{unset} {} LoRA {} left out, since {} cannot be checked without the folders its server loads LoRAs from. Set it to that server's models/loras (and any folder its extra_model_paths.yaml adds).",
                    family.as_str(),
                    if unset == 1 { "entry is" } else { "entries are" },
                    if unset == 1 { "its file" } else { "their files" },
                ),
            ));
        }
        for (e, st) in of {
            if *st == Status::NoFolder {
                continue;
            }
            if let Some(reason) = st.reason(e) {
                let summary = match st {
                    Status::Missing(_) => format!("the LoRA `{}` has no file", e.name),
                    _ => format!("the LoRA `{}` is left out", e.name),
                };
                out.push(finding(Severity::Broken, summary, reason));
            }
        }
    }
    if image.is_some() {
        out.extend(picture_layer_findings(home, &loaded));
    }
    out
}

/// The picture layers' lists (`docs/LORA-DESIGN.md` §4): a list that does
/// not read, which applies nothing, and a name the registry no longer holds
/// as a picture entry, which a picture's result counts without naming. Both
/// named here, for the owner. Not read while the registry itself does not
/// read: every name would look lost.
fn picture_layer_findings(home: &Path, loaded: &crate::loras::Loaded) -> Vec<Finding> {
    use crate::loras::{Family, Layer};
    let mut layers = vec![(
        "the chat's picture settings".to_string(),
        crate::sampling::chat_loras(&crate::sampling::chat_path(home)),
    )];
    for p in crate::persona::Store::load(&home.join("personas")).all() {
        // Read as the turn reads it, so a state.toml that does not parse is
        // damaged here too, not the store's default (review of #751).
        layers.push((
            format!("persona `{}`", p.name),
            crate::persona::loras(&home.join("personas"), &p.name),
        ));
    }
    let mut out = Vec::new();
    for (whose, layer) in layers {
        let finding = |summary: String, detail: String| Finding {
            component: "loras".to_string(),
            severity: Severity::Attention,
            summary,
            detail,
            remedy: None,
        };
        match layer {
            Layer::Damaged(_) => out.push(finding(
                format!("the picture LoRA list of {whose} does not read"),
                "It applies no LoRA, never the chat's, until it is saved again from the page."
                    .into(),
            )),
            Layer::Set(names) if loaded.unreadable.is_none() => {
                for n in names {
                    let held = loaded
                        .entries
                        .iter()
                        .any(|(e, _)| e.name == n && e.model == Family::QwenImage);
                    if !held {
                        out.push(finding(
                            format!("{whose} lists the LoRA `{n}`, which the registry no longer has"),
                            "Pictures are drawn without it. Remove it from the list, or add the entry back.".into(),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// `path` with its longest existing prefix canonicalized and the rest kept —
/// so a configured path that does not exist yet compares on the same side of
/// a symlink as the home does (macOS's `/var` → `/private/var` made a missing
/// `closures/` under an existing home never match it; found in CI on #294).
fn resolve_existing_prefix(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = at.canonicalize() {
            return rest.iter().rev().fold(real, |p: PathBuf, c| p.join(c));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                at = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// The directories under the mecha home the closure guard reads or writes:
/// the shell registry (`runs/shells`), the closure store, and the task-run
/// and trigger-run markers, and mail-rule permissions and action records.
const GUARD_DIRS: [&str; 5] = ["runs", "closures", "taskruns", "triggers", "mail-rules"];

fn mount_reaches(path: &Path, protected: &Path) -> bool {
    let path = resolve_existing_prefix(path);
    let protected = resolve_existing_prefix(protected);
    protected.starts_with(&path) || path.starts_with(&protected)
}

/// The open browser's VMs on a Mac that no run holds (`BROWSER-DESIGN.md`
/// §12.3): one whose owner is provably gone, which the next browse's sweep
/// deletes, and one whose owner cannot be read, which no sweep ever deletes
/// and only the owner can. Read and never changed: doctor does not sweep.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn browser_vm_findings(
    container: &Path,
    listed: &[crate::browser::vm::Listed],
    alive: impl Fn(u32) -> bool,
    started: impl Fn(u32) -> Option<String>,
) -> Vec<Finding> {
    use crate::browser::vm::{fate, Fate};
    let remedy = |id: &str| Remedy {
        description: format!("delete the browser VM `{id}`"),
        argv: vec![
            container.to_string_lossy().into_owned(),
            "delete".into(),
            "--force".into(),
            id.into(),
        ],
        needs_terminal: false,
    };
    let mut out = Vec::new();
    for vm in listed {
        let (summary, detail) = match fate(vm, &alive, &started) {
            Fate::NotOurs | Fate::Live => continue,
            Fate::Reap => (
                format!("browser VM `{}` outlived its run", vm.id),
                "its owner is gone; the next browse deletes it before its own VM starts"
                    .to_string(),
            ),
            Fate::Unreadable(why) => (
                format!("browser VM `{}` is left running", vm.id),
                format!("{why}; only a provably gone owner lets the sweep delete a VM"),
            ),
        };
        out.push(Finding {
            component: "browser".to_string(),
            severity: Severity::Attention,
            summary,
            detail,
            remedy: Some(remedy(&vm.id)),
        });
    }
    out
}

/// [`browser_vm_findings`] for this Mac's VMs; a list that cannot be read
/// is a finding, never silence.
#[cfg(target_os = "macos")]
pub fn check_browser_vms() -> Vec<Finding> {
    match crate::browser::vm::listed_now() {
        Ok(None) => Vec::new(),
        Ok(Some((container, listed))) => browser_vm_findings(
            &container,
            &listed,
            crate::process_alive,
            crate::browser::vm::process_started,
        ),
        Err(why) => vec![Finding::unreadable("browser", "the browser's VMs", why)],
    }
}

/// The browser's image, when the feature is on and that is all a Mac lacks:
/// the one case a start goes on without `browse` (BRM4), named here so a
/// skip that only a start's log said is a finding someone sees.
#[cfg(target_os = "macos")]
pub fn check_browser_image() -> Vec<Finding> {
    browser_image_findings(crate::browser::vm::Vm::find_why().err())
}

/// [`check_browser_image`] given the answer: the two reasons a start goes
/// on without `browse` (BRM4, BRM8) are findings here; a wall that cannot
/// be built refuses every start and says so there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn browser_image_findings(unready: Option<crate::browser::vm::Unready>) -> Vec<Finding> {
    match unready {
        Some(crate::browser::vm::Unready::Image(why)) => vec![Finding {
            component: "browser".to_string(),
            severity: Severity::Attention,
            summary: "an image the browser needs is not here, so every start goes without `browse`"
                .to_string(),
            detail: why,
            remedy: Some(Remedy {
                description: "Get the browser's images (the feature stays on)".to_string(),
                argv: ["mecha", "features", "enable", "browser"]
                    .map(String::from)
                    .to_vec(),
                needs_terminal: false,
            }),
        }],
        Some(crate::browser::vm::Unready::Version(why)) => vec![Finding {
            component: "browser".to_string(),
            severity: Severity::Attention,
            summary: "`container` is not the version the browser is pinned to, so every \
                      start goes without `browse`"
                .to_string(),
            detail: why,
            remedy: None,
        }],
        _ => Vec::new(),
    }
}

/// Whether a confined `shell` is confined away from the mecha home. Not a
/// store, so not in [`examine`]: the caller hands in the loaded `[sandbox]`.
/// An unconfined `shell` is not a finding: it is the stock default, and a
/// finding on every install would keep `doctor` exiting 1 forever (review of
/// #294) — `mecha tools` says it instead. The closure guard (`closure::decide`) and the provenance of
/// every closure record lean on it — an unconfined `shell` can detach from
/// its registered parent and edit `~/.mecha` directly, and a sandbox that
/// mounts the mecha home hands a confined command the shell registry and the
/// closure store (`APPRAISAL-WIRING-DESIGN.md` 1b-2).
pub fn check_shell_confinement(
    sandbox: &crate::sandbox::SandboxConfig,
    home: &Path,
) -> Vec<Finding> {
    let mut out = Vec::new();
    if sandbox.kind == crate::sandbox::Backend::None {
        return out;
    }
    let home = resolve_existing_prefix(home);
    for (how, path) in sandbox
        .writable
        .iter()
        .map(|p| ("writable", p))
        .chain(sandbox.readable.iter().map(|p| ("readable", p)))
    {
        let path = resolve_existing_prefix(path);
        // Protect actor attribution and rule permissions: a mount that contains,
        // or sits inside, one of those directories. `work/` (the run
        // workspace root, which every backend mounts anyway) and `bundles/`
        // (published artifacts) are part of the home and meant to be handed
        // to a run — flagging them would keep `doctor` exiting 1 on a sound
        // config (review of #294).
        let reaches = GUARD_DIRS
            .iter()
            .map(|d| home.join(d))
            .any(|guarded| mount_reaches(&path, &guarded));
        if reaches {
            out.push(Finding {
                component: "sandbox".to_string(),
                // Broken, not Attention: inside a pid-namespaced sandbox the
                // ancestry walk cannot see the host-side registration, so the
                // guard's only protection there is that the home is not
                // mounted — with it mounted, a confined command that clears
                // the posture variable is recorded as the owner (review of
                // #294). The protection is failing now, not overdue.
                severity: Severity::Broken,
                summary: format!("the sandbox mounts the mecha home ({how})"),
                detail: format!(
                    "`{}` in `[sandbox] {how}` contains or sits inside {}, so a confined \
                     command can reach protected actor or mail-rule state. Inside the \
                     sandbox's pid namespace the actor guard cannot see the harness's \
                     registration, so exposing these stores weakens owner attribution. \
                     Mount something narrower.",
                    path.display(),
                    home.display()
                ),
                remedy: None,
            });
        }
    }
    out
}

/// Where the mail crate's stores are — not under the mecha home.
///
/// The mail crate finds its account registry by `$MECHA_MAIL_DIR` and its
/// legacy per-provider stores by `$MECHA_GOOGLE_DIR` / `$MECHA_OUTLOOK_DIR`,
/// each falling back to `~/.mecha/..` under the **real** home, and it ignores
/// `$MECHA_HOME`. Doctor read them as `home.join(..)`, so with any of those
/// variables set it examined a directory nobody writes and reported a dead
/// login as all clear — a reader of somebody else's store has to use their
/// rule for finding it (`onboarding::mail_store_dir`, #428). A value rather
/// than a lookup inside `examine`, so the tests keep pointing at a temp dir.
#[derive(Debug, Clone)]
pub struct MailStores {
    pub registry: Option<PathBuf>,
    /// `(provider, dir)` for each legacy store, `None` where it could not
    /// be located — said as a finding, never dropped, since an unreadable
    /// store is a finding and not an empty one.
    pub legacy: Vec<(&'static str, Option<PathBuf>)>,
}

impl MailStores {
    /// Where the mail crate itself looks, on this machine.
    pub fn of_owner() -> MailStores {
        use crate::onboarding::{legacy_store_dir, mail_store_dir};
        MailStores {
            registry: mail_store_dir(),
            legacy: [
                ("google", "MECHA_GOOGLE_DIR"),
                ("outlook", "MECHA_OUTLOOK_DIR"),
            ]
            .into_iter()
            .map(|(p, var)| (p, legacy_store_dir(p, var)))
            .collect(),
        }
    }

    /// Every store directly under `root` — the layout the fallbacks resolve
    /// to, and what a test's temporary home holds.
    pub fn under(root: &Path) -> MailStores {
        MailStores {
            registry: Some(root.join("mail")),
            legacy: vec![
                ("google", Some(root.join("google"))),
                ("outlook", Some(root.join("outlook"))),
            ],
        }
    }
}

/// Examine every store under `home`, and the mail crate's where it keeps
/// them, and report what is wrong.
///
/// `now` is injected for testability; nothing here consults the clock.
/// Best-effort throughout: each check appends what it found, a failed check
/// appends a finding about the failure, and no check can stop another.
pub fn examine(home: &Path, now: DateTime<Utc>) -> Vec<Finding> {
    #[allow(unused_mut)]
    let mut findings = examine_with(home, &MailStores::of_owner(), now);
    // The one check that reads the machine and not a store, so here and
    // not in `examine_with`: a test's empty home must stay healthy on a
    // Mac whose own vault is installed with FileVault off.
    #[cfg(target_os = "macos")]
    findings.extend(check_filevault(
        Path::new(VAULT_DAEMON_PLIST).exists(),
        filevault_status,
    ));
    findings
}

/// [`examine`], with the mail crate's stores given rather than located.
pub fn examine_with(home: &Path, mail: &MailStores, now: DateTime<Utc>) -> Vec<Finding> {
    let mut findings = Vec::new();
    // The owner's setpoints, read once for the store checks below. A charter
    // that does not load is `check_charter`'s finding; the store checks then
    // read against the harness's constants, as they did before there was a
    // charter — never against a number nobody could parse.
    let charter = crate::charter::Charter::load(&home.join("charter.toml")).ok();
    let charter = charter.as_ref();
    match &mail.registry {
        Some(dir) => findings.extend(check_mail(dir)),
        None => findings.push(Finding::unreadable(
            "mail",
            "the mail account registry",
            "no home directory to find ~/.mecha/mail under, and $MECHA_MAIL_DIR is unset"
                .to_string(),
        )),
    }
    findings.extend(check_legacy_mail(&mail.legacy));
    findings.extend(check_mail_rules(home, mail, now));
    findings.extend(check_outbox(&home.join("outbox"), now, charter));
    findings.extend(check_questions(&home.join("questions"), now, charter));
    findings.extend(check_notifications(home));
    if let Err(e) = crate::capture::auto::AutoStarts::read(home) {
        findings.push(Finding::unreadable(
            "tasks",
            "automatic task starts",
            format!("{e:#}"),
        ));
    }
    findings.extend(check_followups(&home.join("followups"), now));
    findings.extend(check_job_proposals(&home.join("job-proposals")));
    findings.extend(check_browse_proposals(&home.join("browse-proposals")));
    findings.extend(check_workflows(&home.join("workflows")));
    findings.extend(check_statements(home));
    findings.extend(check_frontdoor(&home.join("requests"), now, charter));
    findings.extend(check_triggers(&home.join("triggers"), now, charter));
    findings.extend(check_hud(&home.join("hud"), now));
    findings.extend(check_system_sampler(
        &home.join("system").join("series.sqlite"),
        now,
    ));
    findings.extend(check_charter(&home.join("charter.toml")));
    findings.extend(check_memory_backups(home, now));
    findings.extend(check_corrections(home));
    findings.extend(check_mail_events(home));
    findings.extend(check_work_briefs(home));
    findings.extend(check_sweep(home));
    findings.extend(check_image_learning(home));
    findings.extend(check_runs(&home.join("sessions"), charter));
    findings.extend(check_unfinished_forgets(&home.join("sessions")));
    findings.extend(check_learning(
        &home.join("learning"),
        &home.join("sessions"),
        now,
    ));
    findings.extend(check_rule_commits(&home.join("learning"), now));
    findings.extend(check_rule_files(&home.join("learning")));
    findings.extend(check_harness_overrides(&home.join("learning")));
    findings.extend(check_proposal_review(
        &home.join("learning"),
        &home.join("sessions"),
        now,
    ));
    // The graph store is `~/.mecha-graph`, a hidden sibling of the mecha home
    // by that store's own convention — resolved relative to `home` so a test
    // (or a relocated home) carries its sibling with it.
    if let Some(parent) = home.parent() {
        findings.extend(check_graph_nightly(&parent.join(".mecha-graph"), now));
    }
    sort(&mut findings);
    findings
}

/// Severity first, then component, then insertion order — the shape both the
/// renderer and the JSON output present.
pub fn sort(findings: &mut [Finding]) {
    findings.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.component.cmp(&b.component))
    });
}

// --- dead mail auth ---------------------------------------------------------

/// `auth_error.json`, structurally. The writer is `mecha-mail`'s token
/// lifecycle; the seam is a file of JSON exactly like the frontdoor's
/// directory-of-JSON, which is why core takes no `mecha-mail` dependency to
/// read it.
#[derive(Debug, Deserialize)]
struct AuthMarker {
    at: String,
    message: String,
}

/// `accounts.toml`, structurally, for the same reason. Only the fields doctor
/// needs; unknown ones are ignored.
#[derive(Debug, Default, Deserialize)]
struct MailAccounts {
    #[serde(default, rename = "account")]
    accounts: Vec<MailAccount>,
}

#[derive(Debug, Deserialize)]
struct MailAccount {
    name: String,
    provider: String,
    /// Declared lifetime of the refresh credential, in days. See
    /// `mecha_mail::accounts::AccountEntry::grant_lifetime_days` — absent
    /// means no known expiry, and no warning.
    #[serde(default)]
    grant_lifetime_days: Option<u32>,
}

/// Scan `<mail>/*/auth_error.json`. Presence means a *permanent* refresh
/// failure — the marker is written on `invalid_grant` and cleared by the next
/// successful credential save — so a marker is Broken, not a maybe.
fn check_mail(mail: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    if !mail.is_dir() {
        return out;
    }

    // Provider per account, best-effort: an unparseable registry costs the
    // `--provider` flag on the remedy, never the finding itself.
    let declared: Vec<MailAccount> = std::fs::read_to_string(mail.join("accounts.toml"))
        .ok()
        .and_then(|text| toml::from_str::<MailAccounts>(&text).ok())
        .map(|file| file.accounts)
        .unwrap_or_default();
    let providers: BTreeMap<String, String> = declared
        .iter()
        .map(|a| (a.name.clone(), a.provider.clone()))
        .collect();
    let lifetimes: BTreeMap<String, u32> = declared
        .iter()
        .filter_map(|a| a.grant_lifetime_days.map(|d| (a.name.clone(), d)))
        .collect();

    let entries = match std::fs::read_dir(mail) {
        Ok(entries) => entries,
        Err(e) => {
            out.push(Finding::unreadable(
                "mail",
                "the mail directory",
                format!("{}: {e}", mail.display()),
            ));
            return out;
        }
    };

    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(account) = dir.file_name().and_then(|n| n.to_str()).map(String::from) else {
            continue;
        };
        // A grant that predates the triage scopes refreshes cleanly forever
        // and then 403s the first time something archives. That failure has
        // no marker — nothing has gone wrong yet — so it is read off the
        // credential file directly, structurally, like everything else here.
        out.extend(check_triage_scope(&dir, &account, providers.get(&account)));
        out.extend(check_grant_age(
            &dir,
            &account,
            providers.get(&account),
            lifetimes.get(&account).copied(),
        ));

        let marker_path = dir.join("auth_error.json");
        if !marker_path.is_file() {
            continue;
        }
        let text = match std::fs::read_to_string(&marker_path) {
            Ok(text) => text,
            Err(e) => {
                out.push(Finding::unreadable(
                    "mail",
                    &format!("auth_error.json for `{account}`"),
                    format!("{}: {e}", marker_path.display()),
                ));
                continue;
            }
        };
        match serde_json::from_str::<AuthMarker>(&text) {
            Ok(marker) => {
                let provider = providers.get(&account);
                let mut argv = vec![
                    "mecha-mail".to_string(),
                    "auth".to_string(),
                    account.clone(),
                ];
                if let Some(provider) = provider {
                    argv.push("--provider".to_string());
                    argv.push(provider.clone());
                }
                out.push(Finding {
                    component: "mail".to_string(),
                    severity: Severity::Broken,
                    summary: format!("mail auth for `{account}` is dead"),
                    // The marker's message already names the exact re-auth
                    // command, so it rides in the detail — which also covers
                    // the case where accounts.toml could not say which
                    // provider the remedy needs.
                    detail: format!(
                        "permanent refresh failure since {}: {}",
                        marker.at, marker.message
                    ),
                    remedy: Some(Remedy {
                        description: format!(
                            "re-authenticate the `{account}` account (opens an OAuth flow)"
                        ),
                        argv,
                        needs_terminal: true,
                    }),
                });
            }
            Err(e) => out.push(Finding::unreadable(
                "mail",
                &format!("auth_error.json for `{account}` did not parse"),
                format!("{}: {e}", marker_path.display()),
            )),
        }
    }
    out
}

/// The scope a grant was minted with, as `mecha-mail` records it.
///
/// Read structurally rather than through `mecha-mail`'s type, for the reason
/// the whole module gives: doctor takes no dependency on the crates it
/// examines, and a field it does not know about must not stop it reading the
/// one it does.
#[derive(Debug, serde::Deserialize)]
struct StoredGrant {
    #[serde(default)]
    granted_scopes: Option<String>,
    #[serde(default)]
    granted_at: Option<String>,
}

/// How many days before a grant expires to start saying so.
///
/// Two, because the remedy is a two-minute re-auth that needs a human at a
/// terminal — long enough to survive a weekend-adjacent lapse, short enough
/// that it is not background noise on a 7-day cycle. A warning that fires
/// for most of the grant's life is a warning nobody reads.
const GRANT_WARN_WITHIN_DAYS: i64 = 2;

/// Warn before a grant with a known, fixed lifetime expires.
///
/// This exists because of the 2026-08-11 outage: Google expires the refresh
/// token of an app in *Testing* publishing status exactly 7 days after
/// consent, returns `invalid_grant` when it does — indistinguishable from a
/// revocation — and scheduling went down for three days. Doctor reported it
/// correctly *after* the fact. A recurring, dated failure deserves to be
/// reported before it happens, which is the one thing a marker written on
/// failure can never do.
///
/// Silent unless the lifetime was declared: see
/// `AccountEntry::grant_lifetime_days` for why this is not inferred.
fn check_grant_age(
    dir: &Path,
    account: &str,
    provider: Option<&String>,
    lifetime_days: Option<u32>,
) -> Vec<Finding> {
    let Some(lifetime) = lifetime_days.filter(|d| *d > 0) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(dir.join("oauth.json")) else {
        return Vec::new();
    };
    let Ok(grant) = serde_json::from_str::<StoredGrant>(&text) else {
        return Vec::new(); // already reported by the scope check
    };
    // An un-stamped grant predates the field. Its age is genuinely unknown,
    // and inventing one would either cry wolf or promise safety — so say
    // nothing and let the next re-auth start the clock honestly.
    let Some(granted_at) = grant.granted_at.as_deref() else {
        return Vec::new();
    };
    let Ok(granted) = chrono::DateTime::parse_from_rfc3339(granted_at) else {
        return Vec::new();
    };
    let expires = granted.with_timezone(&chrono::Utc) + chrono::Duration::days(lifetime as i64);
    // Hours, then round *up* to whole days. `num_days()` truncates toward
    // zero, so a grant with 47 hours left reports "1 day" — which is both
    // wrong and the wrong direction, since it makes the warning look more
    // urgent than it is and then says "1 day" again tomorrow.
    let hours_left = (expires - chrono::Utc::now()).num_hours();
    let left = (hours_left as f64 / 24.0).ceil() as i64;
    if left > GRANT_WARN_WITHIN_DAYS {
        return Vec::new();
    }
    let when = if hours_left < 0 {
        "has expired".to_string()
    } else if hours_left < 24 {
        "expires within a day".to_string()
    } else {
        format!("expires in {left} days")
    };
    let mut argv = vec![
        "mecha-mail".to_string(),
        "auth".to_string(),
        account.to_string(),
    ];
    if let Some(p) = provider {
        argv.push("--provider".to_string());
        argv.push(p.clone());
    }
    vec![Finding {
        component: "mail".to_string(),
        severity: Severity::Attention,
        summary: format!("`{account}` sign-in {when}"),
        detail: format!(
            "this grant lasts {lifetime} days from consent ({granted_at}) and refreshing does \
             not extend it. Re-authenticate before it lapses — once it does, the failure looks \
             like a revoked token and every scheduled run using this account stops."
        ),
        remedy: Some(Remedy {
            description: format!("re-authenticate `{account}` now (opens an OAuth flow)"),
            argv,
            needs_terminal: true,
        }),
    }]
}

/// Which scope each provider needs before the triage verbs work. Mirrors
/// `mecha_mail::token::triage_scope_for`; duplicated rather than imported
/// because the seam here is a directory of JSON, not a crate dependency.
fn triage_scope_for(provider: &str) -> Option<&'static str> {
    match provider {
        "google" => Some("gmail.modify"),
        "outlook" | "microsoft" => Some("Mail.ReadWrite"),
        _ => None,
    }
}

/// Report an account whose OAuth grant does not cover archive/spam/read-state.
///
/// Only reported when the provider is known: guessing which scope a grant
/// should carry would turn an unrecognised provider into a permanent false
/// finding, and a doctor that cries wolf stops being read. An **absent**
/// `granted_scopes` counts as not covered, which is correct rather than
/// harsh — every grant written before the field existed predates the scopes
/// too.
///
/// `Attention`, not `Broken`: nothing is failing right now — mail reads,
/// sends and stages drafts exactly as before — but the first archive will
/// fail, and that is precisely the "silence is the likely explanation"
/// shape this severity is for. On a managed Microsoft tenant the remedy may
/// also need an administrator rather than the user, so the detail says so
/// instead of implying a re-auth alone will fix it.
fn check_triage_scope(dir: &Path, account: &str, provider: Option<&String>) -> Vec<Finding> {
    let Some(provider) = provider else {
        return Vec::new();
    };
    let Some(needed) = triage_scope_for(provider) else {
        return Vec::new();
    };
    let path = dir.join("oauth.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        // No credentials is not a scope problem; the account simply is not
        // signed in, which other checks and the first real call will say.
        return Vec::new();
    };
    let Ok(grant) = serde_json::from_str::<StoredGrant>(&text) else {
        return vec![Finding::unreadable(
            "mail",
            &format!("oauth.json for `{account}` did not parse"),
            format!("{}", path.display()),
        )];
    };
    if grant
        .granted_scopes
        .as_deref()
        .is_some_and(|g| g.contains(needed))
    {
        return Vec::new();
    }
    let admin_note = if provider == "outlook" || provider == "microsoft" {
        " Microsoft blocks `Mail.ReadWrite` from end-user consent under its \
         recommended policy, so on a managed tenant an administrator has to \
         grant it to the app registration before this can succeed."
    } else {
        ""
    };
    vec![Finding {
        component: "mail".to_string(),
        severity: Severity::Attention,
        summary: format!("`{account}` cannot archive, spam or mark mail read"),
        detail: format!(
            "the stored grant does not include `{needed}`, so mail_triage will fail on this \
             account. Reading, sending and calendar work are unaffected.{admin_note}"
        ),
        remedy: Some(Remedy {
            description: format!(
                "re-authenticate `{account}` to add the triage scope (opens an OAuth flow)"
            ),
            argv: vec![
                "mecha-mail".to_string(),
                "auth".to_string(),
                account.to_string(),
                "--provider".to_string(),
                provider.clone(),
            ],
            needs_terminal: true,
        }),
    }]
}

#[cfg(test)]
mod grant_age_tests {
    use super::*;

    fn store(dir: &Path, granted_at: Option<&str>) {
        std::fs::create_dir_all(dir).unwrap();
        let stamp = granted_at
            .map(|g| format!(r#","granted_at":"{g}""#))
            .unwrap_or_default();
        std::fs::write(
            dir.join("oauth.json"),
            format!(r#"{{"client_id":"i","access_token":"a","refresh_token":"r","expires_at":1{stamp}}}"#),
        )
        .unwrap();
    }

    fn days_ago(n: i64) -> String {
        (chrono::Utc::now() - chrono::Duration::days(n)).to_rfc3339()
    }

    /// The 7-day Testing clock, reported before it fires rather than after.
    #[test]
    fn a_grant_nearing_its_declared_lifetime_is_reported_early() {
        let tmp = std::env::temp_dir().join(format!("mecha-grant-{}", std::process::id()));
        let g = "google".to_string();

        // Fresh: silent. A warning that fires all week is not a warning.
        store(&tmp, Some(&days_ago(1)));
        assert!(check_grant_age(&tmp, "personal", Some(&g), Some(7)).is_empty());

        // Day 5 of 7 — two days left, inside the window.
        store(&tmp, Some(&days_ago(5)));
        let f = check_grant_age(&tmp, "personal", Some(&g), Some(7));
        assert_eq!(f.len(), 1, "should warn with 2 days left");
        assert!(
            f[0].summary.contains("expires in 2 days"),
            "{}",
            f[0].summary
        );
        assert!(f[0].remedy.as_ref().unwrap().needs_terminal);

        // Under 24h: worded without a misleading whole-day count.
        store(&tmp, Some(&days_ago(7)));
        let f = check_grant_age(&tmp, "personal", Some(&g), Some(7));
        assert!(f[0].summary.contains("within a day"), "{}", f[0].summary);

        // Past it: still a finding, worded as past.
        store(&tmp, Some(&days_ago(9)));
        let f = check_grant_age(&tmp, "personal", Some(&g), Some(7));
        assert!(f[0].summary.contains("has expired"), "{}", f[0].summary);

        // No declared lifetime: silent however old. Not inferred, ever.
        assert!(check_grant_age(&tmp, "personal", Some(&g), None).is_empty());

        // Un-stamped grant: age unknown, so no claim either way.
        store(&tmp, None);
        assert!(check_grant_age(&tmp, "personal", Some(&g), Some(7)).is_empty());

        std::fs::remove_dir_all(&tmp).ok();
    }
}

/// The legacy per-provider stores — `google` and `outlook`, still served by
/// the shipped `mecha-google` and `mecha-outlook` binaries and what
/// `mecha-mail import` exists to migrate — get the same marker written beside
/// their credentials by the same token lifecycle. Each arrives already
/// located by the mail crate's rule (`$MECHA_GOOGLE_DIR` /
/// `$MECHA_OUTLOOK_DIR`, else `~/.mecha/<provider>` under the **real** home,
/// never the mecha home — see [`MailStores::of_owner`]); this joins nothing
/// onto a home. A doctor that reads only the registry layout
/// reports "all clear" over a dead legacy login.
fn check_legacy_mail(stores: &[(&'static str, Option<PathBuf>)]) -> Vec<Finding> {
    let mut out = Vec::new();
    for (provider, dir) in stores {
        let provider = *provider;
        let Some(dir) = dir else {
            out.push(Finding::unreadable(
                "mail",
                &format!("the legacy {provider} store"),
                "no home directory to find it under, and its directory variable is unset",
            ));
            continue;
        };
        let marker_path = dir.join("auth_error.json");
        if !marker_path.is_file() {
            continue;
        }
        let text = match std::fs::read_to_string(&marker_path) {
            Ok(text) => text,
            Err(e) => {
                out.push(Finding::unreadable(
                    "mail",
                    &format!("auth_error.json for the legacy {provider} store"),
                    format!("{}: {e}", marker_path.display()),
                ));
                continue;
            }
        };
        match serde_json::from_str::<AuthMarker>(&text) {
            Ok(marker) => out.push(Finding {
                component: "mail".to_string(),
                severity: Severity::Broken,
                summary: format!("legacy {provider} mail auth is dead"),
                // The marker's message names the exact re-auth command (the
                // writer derives it from the store's directory), so it rides
                // in the detail.
                detail: format!(
                    "permanent refresh failure since {}: {}",
                    marker.at, marker.message
                ),
                remedy: Some(Remedy {
                    description: format!(
                        "bring the legacy {provider} login into the unified registry — \
                         and re-authenticate it per the detail, which no import fixes"
                    ),
                    argv: vec![
                        "mecha-mail".to_string(),
                        "import".to_string(),
                        provider.to_string(),
                        "--provider".to_string(),
                        provider.to_string(),
                    ],
                    needs_terminal: false,
                }),
            }),
            Err(e) => out.push(Finding::unreadable(
                "mail",
                &format!("auth_error.json for the legacy {provider} store did not parse"),
                format!("{}: {e}", marker_path.display()),
            )),
        }
    }
    out
}

// --- stuck outbox items -----------------------------------------------------

/// Read the outbox items directly — one JSON file per item, the store's own
/// on-disk contract — so that examining the store never creates or re-chmods
/// it the way [`crate::outbox::OutboxStore::open`] deliberately does.
fn check_outbox(
    root: &Path,
    now: DateTime<Utc>,
    charter: Option<&crate::charter::Charter>,
) -> Vec<Finding> {
    let mut out = Vec::new();
    if !root.is_dir() {
        return out;
    }
    let patience = Patience::for_store(charter, crate::charter::SensorKind::OutboxAge)
        .expect("an age kind has a patience");
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => {
            out.push(Finding::unreadable(
                "outbox",
                "the outbox directory",
                format!("{}: {e}", root.display()),
            ));
            return out;
        }
    };

    let review = Remedy {
        description: "open the outbox review surface — doctor never releases a draft".to_string(),
        argv: vec!["mecha".into(), "outbox".into(), "review".into()],
        needs_terminal: true,
    };

    let mut stale: Vec<String> = Vec::new();
    let mut pending: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let item: crate::outbox::OutboxItem =
            match std::fs::read_to_string(&path).map(|t| serde_json::from_str(&t)) {
                Ok(Ok(item)) => item,
                Ok(Err(e)) => {
                    out.push(Finding::unreadable(
                        "outbox",
                        &format!(
                            "item {} did not parse",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        format!("{}: {e}", path.display()),
                    ));
                    continue;
                }
                Err(e) => {
                    out.push(Finding::unreadable(
                        "outbox",
                        &format!(
                            "item {} could not be read",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        format!("{}: {e}", path.display()),
                    ));
                    continue;
                }
            };
        if item.status != "pending" {
            continue;
        }
        pending += 1;
        if let Some(error) = &item.error {
            out.push(Finding {
                component: "outbox".to_string(),
                severity: Severity::Broken,
                summary: format!("release failed: {error}"),
                detail: format!(
                    "{} · {} — still pending; the draft is good, the delivery was not",
                    item.id, item.summary
                ),
                remedy: Some(review.clone()),
            });
        } else if age_of(&item.created_at, now).is_some_and(|age| age > patience.after) {
            stale.push(format!(
                "{} · {} — staged {}",
                item.id,
                item.summary,
                render_age(now, &item.created_at)
            ));
        }
    }

    if !stale.is_empty() {
        // read_dir order is arbitrary; ids sort by staging time.
        stale.sort();
        out.push(Finding {
            component: "outbox".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} draft{} pending for more than {}",
                stale.len(),
                if stale.len() == 1 { "" } else { "s" },
                patience.describe()
            ),
            detail: stale.join("\n"),
            remedy: Some(review.clone()),
        });
    }
    // The count kind has no harness constant to fall back to: how many
    // drafts may wait is the owner's number or nobody's, so this fires only
    // where a charter line names one.
    if let Some((crate::charter::Setpoint::Count(max), text, line)) =
        owner_setpoint(charter, crate::charter::SensorKind::OutboxWaiting)
    {
        if pending > max {
            out.push(Finding {
                component: "outbox".to_string(),
                severity: Severity::Attention,
                summary: format!(
                    "{pending} drafts pending, past the {text} setpoint on charter line `{line}`"
                ),
                detail: format!(
                    "the line says at most {text} should wait on you; {pending} do. Every one is \
                     yours to release or reject — doctor never does either"
                ),
                remedy: Some(review),
            });
        }
    }
    out
}

// --- questions nobody answered ----------------------------------------------

/// A question older than this has most likely been missed rather than
/// deliberately left.
///
/// **Shorter than a stale draft's 48h, and deliberately so.** A pending draft
/// is work already done, sitting safely until someone looks. An unanswered
/// question is a *delegation frozen mid-flight*: the run stopped, the task is
/// parked in `waiting`, and nothing moves until a person types one sentence.
/// The cost of the wait is higher, so the patience is shorter.
const UNANSWERED_QUESTION_AFTER: chrono::Duration = chrono::Duration::hours(24);

/// Read the question records directly, for the reason [`check_outbox`] does:
/// an examination that creates or re-chmods the store is measuring itself.
fn check_questions(
    root: &Path,
    now: DateTime<Utc>,
    charter: Option<&crate::charter::Charter>,
) -> Vec<Finding> {
    let mut out = Vec::new();
    if !root.is_dir() {
        // Never asked is not a problem, and must not read as one. A machine
        // that has delegated no tasks looks exactly like this.
        return out;
    }
    let patience = Patience::for_store(charter, crate::charter::SensorKind::QuestionLatency)
        .expect("an age kind has a patience");
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => {
            out.push(Finding::unreadable(
                "questions",
                "the question store",
                format!("{}: {e}", root.display()),
            ));
            return out;
        }
    };

    let mut stale: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let q: crate::questions::Question =
            match std::fs::read_to_string(&path).map(|t| serde_json::from_str(&t)) {
                Ok(Ok(q)) => q,
                Ok(Err(e)) => {
                    out.push(Finding::unreadable(
                        "questions",
                        &format!(
                            "question {} did not parse",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        format!("{}: {e}", path.display()),
                    ));
                    continue;
                }
                Err(e) => {
                    out.push(Finding::unreadable(
                        "questions",
                        &format!(
                            "question {} could not be read",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        format!("{}: {e}", path.display()),
                    ));
                    continue;
                }
            };
        if !q.is_open() {
            continue;
        }
        if age_of(&q.asked_at, now).is_some_and(|age| age > patience.after) {
            stale.push(format!(
                "{} · {} — asked {}",
                crate::questions::QuestionStore::short(&q.id),
                q.summary(),
                render_age(now, &q.asked_at)
            ));
        }
    }

    if !stale.is_empty() {
        stale.sort();
        out.push(Finding {
            component: "questions".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} question{} unanswered for more than {} — {} run{} cannot continue",
                stale.len(),
                if stale.len() == 1 { "" } else { "s" },
                patience.describe(),
                stale.len(),
                if stale.len() == 1 { "" } else { "s" }
            ),
            detail: stale.join("\n"),
            // Lists rather than answers, on doctor's rule: findings propose
            // and a human disposes. An answer is the owner's words, and a
            // remedy that supplied them would be inventing the thing the
            // question exists to obtain.
            remedy: Some(Remedy {
                description: "see what the agent is stuck on — doctor never answers for you"
                    .to_string(),
                argv: vec!["mecha".into(), "questions".into(), "list".into()],
                needs_terminal: true,
            }),
        });
    }
    out
}

// --- follow-ups -------------------------------------------------------------

/// The follow-up store's distress: records that cannot be read — which stop
/// every new proposal until they are fixed (`FollowUpStore::propose`) — and
/// proposals still undecided after the time they named, a reminder the owner
/// never agreed to and that is now late. Read without creating the store:
/// never proposed is not a problem.
fn check_followups(root: &Path, now: DateTime<Utc>) -> Vec<Finding> {
    let mut out = Vec::new();
    if !root.is_dir() {
        return out;
    }
    let store = crate::followup::FollowUpStore::open_unchecked(root.to_path_buf());
    let (items, skipped) = match store.items_counting() {
        Ok(read) => read,
        Err(e) => {
            out.push(Finding::unreadable(
                "followups",
                "the follow-up store",
                format!("{}: {e:#}", root.display()),
            ));
            return out;
        }
    };
    if skipped > 0 {
        out.push(Finding::unreadable(
            "followups",
            &format!(
                "{skipped} follow-up record{} could not be read — no conversation can propose \
                 another until {} fixed or removed",
                if skipped == 1 { "" } else { "s" },
                if skipped == 1 { "it is" } else { "they are" }
            ),
            root.display().to_string(),
        ));
    }
    let mut late: Vec<String> = items
        .iter()
        .filter(|f| f.is_proposed() && f.due_at <= now)
        .map(|f| {
            format!(
                "{} · {} — was due {}",
                crate::followup::short(&f.id),
                f.what,
                render_age(now, &f.due_at.to_rfc3339())
            )
        })
        .collect();
    if !late.is_empty() {
        late.sort();
        out.push(Finding {
            component: "followups".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} proposed follow-up{} still undecided past {} own time",
                late.len(),
                if late.len() == 1 { "" } else { "s" },
                if late.len() == 1 { "its" } else { "their" }
            ),
            detail: late.join("\n"),
            // A list, not a decision: accepting schedules a reminder on the
            // owner's word, and doctor never speaks it for them.
            remedy: Some(Remedy {
                description: "accept or reject them — doctor never decides for you".to_string(),
                argv: vec!["mecha".into(), "followups".into(), "list".into()],
                needs_terminal: true,
            }),
        });
    }
    out
}

/// Proposed jobs (`job_proposal.rs`): only whether the store reads whole. A
/// proposal left undecided is the owner's queue, which Home counts; it has
/// no time of its own to run past, as a follow-up has.
fn check_job_proposals(root: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    if !root.is_dir() {
        return out;
    }
    let store = crate::job_proposal::JobProposalStore::open_unchecked(root.to_path_buf());
    match store.items_counting() {
        Ok((_, 0)) => {}
        Ok((_, skipped)) => out.push(Finding::unreadable(
            "proposed_jobs",
            &format!(
                "{skipped} proposed job record{} could not be read — no conversation can propose \
                 another until {} fixed or removed",
                if skipped == 1 { "" } else { "s" },
                if skipped == 1 { "it is" } else { "they are" }
            ),
            root.display().to_string(),
        )),
        Err(e) => out.push(Finding::unreadable(
            "proposed_jobs",
            "the job proposal store",
            format!("{}: {e:#}", root.display()),
        )),
    }
    out
}

/// The workflow store (`workflow.rs`): whether every file in it reads. A
/// task whose file does not is one whose wait or follow-up never comes.
fn check_workflows(root: &Path) -> Vec<Finding> {
    if !root.is_dir() {
        return Vec::new();
    }
    match crate::workflow::WorkflowStore::at(root).readable() {
        Ok((_, unread)) => unread
            .into_iter()
            .map(|e| {
                Finding::unreadable(
                    "workflows",
                    "a task's workflow: its waits, follow-ups and reminders are stopped",
                    // The file, never the parse error: that can quote it.
                    e.to_string(),
                )
            })
            .collect(),
        Err(e) => vec![Finding::unreadable(
            "workflows",
            "the workflow store",
            format!("{}: {e:#}", root.display()),
        )],
    }
}

/// Proposed browses (`browse_proposal.rs`): whether the store reads whole,
/// the proposed jobs' rule.
fn check_browse_proposals(root: &Path) -> Vec<Finding> {
    if !root.is_dir() {
        return Vec::new();
    }
    let store = crate::browse_proposal::BrowseProposalStore::open_unchecked(root.to_path_buf());
    match store.items_counting() {
        Ok((_, 0)) => Vec::new(),
        Ok((_, skipped)) => vec![Finding::unreadable(
            "proposed_browses",
            &format!(
                "{skipped} proposed browse record{} could not be read — no conversation can \
                 propose another until {} fixed or removed",
                if skipped == 1 { "" } else { "s" },
                if skipped == 1 { "it is" } else { "they are" }
            ),
            root.display().to_string(),
        )],
        Err(e) => vec![Finding::unreadable(
            "proposed_browses",
            "the proposed browse store",
            format!("{}: {e:#}", root.display()),
        )],
    }
}

/// Where the Mac vault's installer puts its daemon: its presence is what
/// says the vault is installed here.
#[cfg(target_os = "macos")]
const VAULT_DAEMON_PLIST: &str = "/Library/LaunchDaemons/mecha.vault.plist";

/// What `fdesetup status` says, or why it could not be asked.
#[cfg(target_os = "macos")]
fn filevault_status() -> Result<String, String> {
    let out = std::process::Command::new("/usr/bin/fdesetup")
        .arg("status")
        .output()
        .map_err(|e| format!("`fdesetup status` could not be run: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`fdesetup status` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// On a Mac the vault's key is a plain file that only FileVault keeps from
/// a copied disk (`VAULT-DESIGN.md` §12.2, owner's ruling 2026-12-17: the
/// installer refuses without it, and afterwards it is warned of, never a
/// refused start). Asked only where the vault is installed.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn check_filevault(
    vault_installed: bool,
    status: impl FnOnce() -> Result<String, String>,
) -> Vec<Finding> {
    if !vault_installed {
        return Vec::new();
    }
    let said = match status() {
        Ok(said) if said.starts_with("FileVault is On") => return Vec::new(),
        Ok(said) => said,
        Err(why) => return vec![Finding::unreadable("invoices", "FileVault's state", why)],
    };
    vec![Finding {
        component: "invoices".into(),
        severity: Severity::Broken,
        summary: "FileVault is not on, so the vault's key file is readable from a copied disk"
            .into(),
        detail: format!(
            "`fdesetup status` says: {said}. On a Mac the vault's key is a file only its user \
             reads, and with the disk unencrypted anyone holding the disk reads it, and with it \
             every secret in the vault."
        ),
        remedy: None,
    }]
}

/// The owner's marks of card statements (`statement::Marks`): only whether
/// each month's file reads. One that does not is a month no mail can be
/// marked for, since the month's list is added up from that file. Whether
/// the vault holds the same list is not asked: that is a socket, and this
/// reads files.
fn check_statements(home: &Path) -> Vec<Finding> {
    let months = match crate::statement::Marks::under(home).months() {
        Ok(months) => months,
        Err(why) => {
            return vec![Finding::unreadable(
                "invoices",
                "the marked card statements",
                why,
            )]
        }
    };
    months
        .into_iter()
        .filter_map(|(month, marked)| {
            let why = marked.err()?;
            Some(Finding::unreadable(
                "invoices",
                &format!(
                    "the card statements marked for {month} — no mail can be marked for that \
                     month until the file is fixed or removed"
                ),
                why,
            ))
        })
        .collect()
}

// --- frontdoor --------------------------------------------------------------

/// The owner-facing request states — `frontdoor::WAITING_ON_OWNER`, one
/// list shared with the `request_closure` sensor so the finding and the
/// reading measure the same requests.
const WAITING_ON_ME: [&str; 3] = crate::frontdoor::WAITING_ON_OWNER;

/// Read the request records directly, for the same no-side-effects reason as
/// the outbox — [`crate::frontdoor::Frontdoor::open`] creates the directory.
fn check_frontdoor(
    root: &Path,
    now: DateTime<Utc>,
    charter: Option<&crate::charter::Charter>,
) -> Vec<Finding> {
    let mut out = Vec::new();
    if !root.is_dir() {
        return out;
    }
    let patience = Patience::for_store(charter, crate::charter::SensorKind::RequestClosure)
        .expect("an age kind has a patience");
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => {
            out.push(Finding::unreadable(
                "frontdoor",
                "the request store",
                format!("{}: {e}", root.display()),
            ));
            return out;
        }
    };

    let list = Remedy {
        description: "list the frontdoor queue".to_string(),
        argv: vec!["mecha".into(), "frontdoor".into(), "list".into()],
        needs_terminal: false,
    };

    let mut stale: Vec<(i64, String)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(Ok(record)) = std::fs::read_to_string(&path)
            .map(|t| serde_json::from_str::<crate::frontdoor::Record>(&t))
        else {
            // The frontdoor store itself skips unreadable records; doctor
            // says so instead, because silent skipping is the disease here.
            out.push(Finding::unreadable(
                "frontdoor",
                &format!(
                    "request {} did not parse",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
                path.display().to_string(),
            ));
            continue;
        };
        // A booking that never settled, whatever stopped it.
        //
        // Every way a booking fails to reach a calendar looks the same from
        // here, which is the point: the sweep bails before `append` when
        // freebusy is short, returns early when the create errors, or simply
        // is not running — and on a machine with no mail configured there is
        // no sweep to begin with. Such a record is in neither `created` nor
        // `conflicted`, so it never settles, stays `drained`, and `drained`
        // is outside `WAITING_ON_OWNER` — which is what the stale-request
        // finding below, the `request_closure` sensor and the Slack card all
        // read. Before bookings were settled at all it reached `extracted`
        // and was watched from there; this is what replaces that.
        //
        // Deliberately **store-local**: it asks how long the record has sat,
        // not what `bookings.jsonl` says. That ledger is the calendar's
        // record, absent wherever mail is unconfigured — which is one of the
        // causes this has to catch.
        if record.booking().is_some()
            && record.valid
            && record.state == crate::frontdoor::DRAINED
            && request_age(&record, now).is_some_and(|age| age > patience.after)
        {
            out.push(Finding {
                component: "frontdoor".to_string(),
                severity: Severity::Broken,
                summary: format!("booking {} has not reached your calendar", record.seq),
                detail: format!(
                    "{} ({}) — received {}, and the sweep has still not created an event \
                     for it. Check that `mecha-mail bookings` is running and that every \
                     account is authenticated; the requester is holding a confirmation \
                     page meanwhile.",
                    record.seq,
                    record.type_id,
                    render_age(now, &record.created_at)
                ),
                remedy: Some(list.clone()),
            });
        }
        if record.state == crate::frontdoor::EXTRACTION_FAILED {
            out.push(Finding {
                component: "frontdoor".to_string(),
                severity: Severity::Broken,
                summary: format!(
                    "request {} failed extraction and waits for a human",
                    record.seq
                ),
                detail: format!(
                    "{} ({}) — {}",
                    record.seq,
                    record.type_id,
                    record
                        .extraction_error
                        .as_deref()
                        .unwrap_or("no error recorded")
                ),
                remedy: Some(list.clone()),
            });
        } else if WAITING_ON_ME.contains(&record.state.as_str())
            && request_age(&record, now).is_some_and(|age| age > patience.after)
        {
            stale.push((
                record.seq,
                format!(
                    "{} ({}) — {}, received {}",
                    record.seq,
                    record.type_id,
                    record.state,
                    render_age(now, &record.created_at)
                ),
            ));
        }
    }

    if !stale.is_empty() {
        // read_dir order is arbitrary; the queue reads oldest-first by seq.
        stale.sort_by_key(|(seq, _)| *seq);
        out.push(Finding {
            component: "frontdoor".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} request{} waiting on you for more than {}",
                stale.len(),
                if stale.len() == 1 { "" } else { "s" },
                patience.describe()
            ),
            detail: stale
                .into_iter()
                .map(|(_, line)| line)
                .collect::<Vec<_>>()
                .join("\n"),
            remedy: Some(list),
        });
    }
    out
}

/// How long a request has waited: from when it arrived here (`drained_at`),
/// falling back to when the stranger sent it. Unparseable stamps mean the age
/// is unknown, and unknown never counts as stale — a doctor that guesses is
/// worse than one that says nothing.
fn request_age(record: &crate::frontdoor::Record, now: DateTime<Utc>) -> Option<chrono::Duration> {
    age_of(record.arrived_at(), now)
}

// --- trigger health ---------------------------------------------------------

/// How many recent runs the reliability check averages over.
///
/// Five, because one bad morning is not a trend and a long window would hide a
/// trigger that broke this week behind a month of health.
const HEALTH_WINDOW: usize = 5;

/// Below this many calls in the window, no rate is reported.
///
/// A rate over three calls is noise, and a doctor that cries wolf stops being
/// read — the same reasoning as the scope check declining to guess.
const HEALTH_MIN_CALLS: u32 = 10;

/// The share of failed calls that is worth a human's attention.
///
/// A third. Deliberately not near-zero: a model that tries a path, is told it
/// does not exist, and tries the right one has done nothing wrong, and errors
/// are how a run learns about its environment. What this is looking for is a
/// trigger whose environment has moved out from under it.
const HEALTH_ERROR_RATE: f64 = 1.0 / 3.0;

/// Read the trigger files and the ledger directly — same reason as above:
/// [`crate::trigger::TriggerStore::open`] creates and re-chmods the root.
/// `charter` is the one `check` loaded; a trigger's optional `serves` is
/// checked against it exactly as `TriggerStore` checks it at load, because a
/// trigger refused there silently stops firing while a bare TOML parse here
/// would call it healthy (found on review of the structural-anchor PR).
fn check_triggers(
    root: &Path,
    now: DateTime<Utc>,
    charter: Option<&crate::charter::Charter>,
) -> Vec<Finding> {
    let mut out = Vec::new();
    if !root.is_dir() {
        return out;
    }
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => {
            out.push(Finding::unreadable(
                "triggers",
                "the trigger store",
                format!("{}: {e}", root.display()),
            ));
            return out;
        }
    };

    let pause = crate::trigger::TriggerStore::paused_at(root);
    if let Some(paused) = &pause {
        out.push(Finding {
            component: "triggers".into(),
            severity: Severity::Attention,
            summary: paused.to_string(),
            detail: "To start schedules again, run `mecha trigger resume`.".into(),
            remedy: None,
        });
    }
    let mut triggers: Vec<crate::trigger::Trigger> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        match std::fs::read_to_string(&path).map(|t| toml::from_str::<crate::trigger::Trigger>(&t))
        {
            Ok(Ok(mut trigger)) => {
                trigger.name = name;
                if let Err(e) = trigger.check_serves(charter.ok_or("the charter could not be read"))
                {
                    out.push(Finding {
                        component: "triggers".to_string(),
                        severity: Severity::Attention,
                        summary: format!(
                            "trigger `{}` will not load, so it will not fire",
                            trigger.name
                        ),
                        detail: format!("{e:#}"),
                        // `show`, `enable`/`disable` and `run` all load the
                        // file through `check_serves` and refuse it too; `edit`
                        // reads by path and still opens it (found on review).
                        remedy: Some(Remedy {
                            description: format!(
                                "fix or remove `serves` — `{}` cannot be shown, run or \
                                 disabled while it will not load",
                                trigger.name
                            ),
                            argv: vec![
                                "mecha".into(),
                                "trigger".into(),
                                "edit".into(),
                                trigger.name.clone(),
                            ],
                            needs_terminal: true,
                        }),
                    });
                    continue;
                }
                triggers.push(trigger);
            }
            _ => out.push(Finding::unreadable(
                "triggers",
                &format!("trigger file `{name}.toml` did not parse"),
                path.display().to_string(),
            )),
        }
    }

    // One ledger scan for both questions: the newest row that actually *ran*
    // per trigger, and the newest *accounted slot* per trigger (manual runs
    // carry no slot, so they are invisible to the schedule on purpose).
    let mut recent: BTreeMap<String, Vec<crate::trigger::RunRecord>> = BTreeMap::new();
    let mut last_slot: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
    let ledger = root.join("runs.jsonl");
    if ledger.is_file() {
        match std::fs::read_to_string(&ledger) {
            Ok(text) => {
                for line in text.lines().filter(|l| !l.trim().is_empty()) {
                    // A torn line is the store's problem, not this row's
                    // neighbours': skip it the way the ledger reader does.
                    let Ok(row) = serde_json::from_str::<crate::trigger::RunRecord>(line) else {
                        continue;
                    };
                    if let Some(slot) = row.slot {
                        let newest = last_slot.entry(row.trigger.clone()).or_insert(slot);
                        if slot > *newest {
                            *newest = slot;
                        }
                    }
                    // A skip is a row, not a run: a skipped-stale or
                    // skipped-overlap appended after an error is bookkeeping,
                    // not a recovery, and keying on the literal last row let
                    // it hide the failure the operator needed to see.
                    // A run that ended on a question is a run (A1).
                    if row.status.ran() {
                        let window = recent.entry(row.trigger.clone()).or_default();
                        // One place per slot: a retry takes its slot's
                        // place, or one failed morning would fill four of
                        // the five and hide what the window is read for.
                        // Anywhere in the window, not only its tail: a manual
                        // run between attempts carries no slot.
                        if let Some(i) = row
                            .slot
                            .and_then(|slot| window.iter().position(|r| r.slot == Some(slot)))
                        {
                            window.remove(i);
                        }
                        window.push(row);
                        if window.len() > HEALTH_WINDOW {
                            window.remove(0);
                        }
                    }
                }
            }
            Err(e) => out.push(Finding::unreadable(
                "triggers",
                "the run ledger",
                format!("{}: {e}", ledger.display()),
            )),
        }
    }

    // Use the same definition and zone as the clock, even for files
    // without an explicit created_at or timezone. Never open a store here.
    let store = crate::trigger::TriggerStore::existing_at(root);
    let fallback = std::cell::OnceCell::new();
    for trigger in &triggers {
        if !trigger.enabled {
            continue;
        }

        if let Some(store) = store.as_ref().filter(|_| trigger.check.is_some()) {
            let zone = trigger.tz(*fallback.get_or_init(|| {
                let path = root.parent()?.join("config.toml");
                crate::config::Config::load_layers(Some(&path), None)
                    .ok()?
                    .agent
                    .timezone()
            }));
            let mut definition = trigger.clone();
            if definition.created_at.is_none() {
                definition.created_at = std::fs::metadata(store.path_of(&trigger.name))
                    .and_then(|m| m.modified())
                    .ok()
                    .map(DateTime::<Utc>::from);
            }
            let health = store.check_failures(&definition, zone);
            match health {
                Ok(Some(f)) if f.count >= crate::trigger::CheckFailures::ALERT_AT => {
                    out.push(Finding {
                        component: "triggers".into(),
                        severity: Severity::Attention,
                        summary: format!(
                            "trigger `{}` check keeps failing ({})",
                            trigger.name,
                            crate::appraisal::enum_name(&f.failure)
                        ),
                        detail: f.description(zone),
                        remedy: Some(Remedy {
                            description: format!("inspect the check on `{}`", trigger.name),
                            argv: vec![
                                "mecha".into(),
                                "trigger".into(),
                                "show".into(),
                                "--".into(),
                                trigger.name.clone(),
                            ],
                            needs_terminal: false,
                        }),
                    })
                }
                Err(_) => out.push(Finding::unreadable(
                    "triggers",
                    &format!("check state for `{}`", trigger.name),
                    "The check state could not be read.",
                )),
                _ => {}
            }
        }

        // The most recent run failed: a manual run is the safe probe, because
        // it records a row with no slot and so never advances the schedule.
        let window = recent.get(&trigger.name);
        if let Some(row) = window.and_then(|w| w.last()) {
            if row.status == crate::trigger::RunStatus::Error {
                out.push(Finding {
                    component: "triggers".to_string(),
                    severity: Severity::Attention,
                    summary: format!("trigger `{}`'s most recent run failed", trigger.name),
                    detail: format!(
                        "started {}: {}",
                        row.started_at.to_rfc3339(),
                        row.error.as_deref().unwrap_or("no error recorded")
                    ),
                    remedy: Some(Remedy {
                        description: format!(
                            "run `{}` by hand — a manual run is evidence, not a fire; it never advances the schedule",
                            trigger.name
                        ),
                        argv: vec![
                            "mecha".into(),
                            "trigger".into(),
                            "run".into(),
                            trigger.name.clone(),
                        ],
                        needs_terminal: false,
                    }),
                });
            }
        }

        // Reliability across the window. An unattended run has nobody
        // watching it fail: the briefing still arrives, the ledger still says
        // `ok`, and a trigger failing a third of its calls looks exactly like
        // one that works. Silent below a floor of calls, because a rate over
        // three of them is noise, and unknown is never a finding.
        let (calls, errors) = window
            .map(|w| {
                w.iter().fold((0u32, 0u32), |(c, e), r| {
                    (c + r.tool_calls, e + r.tool_errors)
                })
            })
            .unwrap_or((0, 0));
        if calls >= HEALTH_MIN_CALLS && f64::from(errors) / f64::from(calls) >= HEALTH_ERROR_RATE {
            let runs = window.map(Vec::len).unwrap_or(0);
            out.push(Finding {
                component: "triggers".to_string(),
                severity: Severity::Attention,
                summary: format!(
                    "trigger `{}` failed {errors} of {calls} tool calls",
                    trigger.name
                ),
                detail: format!(
                    "across its last {runs} run(s){}. A run's answer arrives either way, so this is invisible in the ledger's status — and per-step reliability is what decides how long a task the run can finish, so a third of the calls failing is not a third of the work lost.",
                    if window.is_some_and(|w| w.last().is_some_and(|r| r.ended_on_failed_call)) {
                        ", and the most recent run answered with its last call failed"
                    } else {
                        ""
                    }
                ),
                // Reading is the remedy: what to change is in the transcript,
                // and doctor never decides that.
                remedy: Some(Remedy {
                    description: format!("read `{}`'s recent runs", trigger.name),
                    argv: vec![
                        "mecha".into(),
                        "trigger".into(),
                        "show".into(),
                        trigger.name.clone(),
                    ],
                    needs_terminal: false,
                }),
            });
        }

        // The null run: it fired, it succeeded, and it did nothing. The rate
        // check above cannot see this one — a rate over zero calls is
        // undefined rather than bad — so a trigger that made thirty calls a
        // morning and now makes none is silent in every signal the ledger
        // carries. Found by a sibling arc hitting the same shape one layer
        // down, where `mecha mail classify` returned success having classified
        // 0 of 16.
        //
        // Measured against the trigger's *own* history, never an absolute
        // floor: a prompt that legitimately needs no tools makes zero calls
        // every morning, and a check that called that broken would be wrong
        // about the healthiest trigger on the machine. So the earlier runs in
        // the window have to show the work that stopped.
        if let Some(window) = window {
            let newest = window.last();
            let before: u32 = window[..window.len().saturating_sub(1)]
                .iter()
                .map(|r| r.tool_calls)
                .sum();
            // Only an `ok` run: an errored one already has a finding above,
            // and two findings for one fact leave neither meaning anything.
            let stopped = newest
                .is_some_and(|r| r.tool_calls == 0 && r.status == crate::trigger::RunStatus::Ok)
                && before >= HEALTH_MIN_CALLS;
            if stopped {
                out.push(Finding {
                    component: "triggers".to_string(),
                    severity: Severity::Attention,
                    summary: format!(
                        "trigger `{}`'s most recent run did no work",
                        trigger.name
                    ),
                    detail: format!(
                        "it succeeded having made no tool calls, where its previous {} run(s) made {before}. A run that does nothing and reports success is indistinguishable from a healthy one in every other signal — the status is `ok`, the schedule advanced, and the answer arrived.",
                        window.len() - 1
                    ),
                    remedy: Some(Remedy {
                        description: format!("read `{}`'s recent runs", trigger.name),
                        argv: vec![
                            "mecha".into(),
                            "trigger".into(),
                            "show".into(),
                            trigger.name.clone(),
                        ],
                        needs_terminal: false,
                    }),
                });
            }
        }

        // A catch-up-always trigger whose accounted slots stopped advancing:
        // a healthy daemon fires the most recent slot every tick, so more
        // than two slots newer than the last accounted one means nothing is
        // ticking at all. Cheap by construction — three `prev_at_or_before`
        // calls, no schedule re-derivation.
        if pause.is_some() || trigger.catch_up != crate::trigger::CatchUp::Always {
            continue;
        }
        let Some(anchor) = last_slot.get(&trigger.name).copied().or(trigger.created_at) else {
            // No ledger row and no creation stamp: there is no baseline to
            // measure staleness against, and unknown is not stale.
            continue;
        };
        let tz = trigger.tz(None);
        let step = chrono::Duration::seconds(1);
        let missed_more_than_two = trigger
            .schedule
            .prev_at_or_before(now, tz)
            .and_then(|s0| trigger.schedule.prev_at_or_before(s0 - step, tz))
            .and_then(|s1| trigger.schedule.prev_at_or_before(s1 - step, tz))
            .is_some_and(|s2| s2 > anchor);
        if missed_more_than_two {
            out.push(Finding {
                component: "triggers".to_string(),
                severity: Severity::Attention,
                summary: format!("trigger `{}` has missed more than two slots", trigger.name),
                detail: format!(
                    "last accounted slot {}; with catch_up=always a healthy scheduler fires \
                     the most recent slot every tick, so the daemon or its timer may be down \
                     (systemctl --user status mecha-triggers)",
                    anchor.to_rfc3339()
                ),
                // No argv on purpose: running the trigger by hand would not
                // restart whatever stopped ticking.
                remedy: None,
            });
        }
    }
    out
}

// --- run quality ------------------------------------------------------------

/// How many sessions back a run-quality check reads.
///
/// Doctor runs in one pass with no network and no model, and each session is
/// a file read — so this is a budget, not a claim about relevance. Two hundred
/// covers weeks of ordinary use and stays well inside "fast enough to run
/// whenever you wonder".
pub const RUNS_WINDOW: usize = 200;

/// Below this many runs *for one model*, no rate is reported.
///
/// Twenty rather than the trigger check's ten, because these rates are
/// population statistics across mixed work rather than one job doing the same
/// thing every morning, and the noise is correspondingly higher.
pub const RUNS_MIN: usize = 20;

/// The share of runs finishing over a failed call that is worth saying out
/// loud. Deliberately high: rule-based evaluators are measured to *under*
/// report success — they mark good trajectories as failures more often than
/// humans do (AgentRewardBench) — so a low bar here would fire constantly on
/// runs that were fine, and a doctor that cries wolf stops being read.
const ENDED_ON_FAILURE_RATE: f64 = 0.20;

/// The share of attempted tool calls the environment refuses.
const TOOL_ERROR_RATE: f64 = 0.25;

/// And below this many *calls* across the window, no rate at all. Runs and
/// calls are different denominators: twenty runs can hold four calls.
const RUNS_MIN_CALLS: u64 = 20;

/// The share of runs the *harness* cut short. The cancellations — `Stopped`,
/// `Parked`, `Shutdown`, and the older unknown-which `Interrupted` — are
/// excluded from the numerator by [`cut_short`]: a person pressing Ctrl-C is
/// the system working, and counting it would make an attentive user look
/// like a problem.
const CUT_SHORT_RATE: f64 = 0.25;

/// Did the harness end this run? One definition, on [`crate::agent::StopCause`],
/// shared with the candidate gate's metric — see its doc for why there were two.
fn cut_short(stats: &crate::session::RunStats) -> bool {
    stats.stop_cause.is_some_and(|c| c.cut_short())
}

/// The HUD store: a board that does not load, a loader whose last refresh
/// was refused or failed, a dataset gone stale, and a `sources.toml` that does
/// not parse. A refused refresh keeps the previous dataset and says so only on
/// the board's own page — without this it is a guard that fired and said
/// nothing (LIVE-DASHBOARD-DESIGN §8 step 2).
fn check_hud(dir: &Path, now: DateTime<Utc>) -> Vec<Finding> {
    use crate::hud::store::{Event, Store};
    if !dir.exists() {
        return Vec::new();
    }
    let store = Store::at(dir);
    let mut out = Vec::new();
    match store.sources() {
        Err(e) => out.push(Finding::unreadable("hud", "hud/sources.toml", e)),
        Ok(Err(r)) => out.push(Finding {
            component: "hud".into(),
            severity: Severity::Broken,
            summary: "hud: sources.toml does not load — no loader can refresh".into(),
            detail: r.to_string(),
            remedy: None,
        }),
        Ok(Ok(_)) => {}
    }
    let boards = match store.status(now) {
        Ok(boards) => boards,
        Err(e) => {
            out.push(Finding::unreadable("hud", "the hud boards", e));
            return out;
        }
    };
    let refresh = |id: &str| Remedy {
        description: format!("refresh board {id} now and show what each loader did"),
        argv: vec!["mecha".into(), "hud".into(), "refresh".into(), id.into()],
        needs_terminal: false,
    };
    for board in boards {
        if !board.refusals.is_empty() {
            out.push(Finding {
                component: "hud".into(),
                severity: Severity::Broken,
                summary: format!("hud board {} does not load", board.id),
                detail: board.refusals.join("\n"),
                remedy: None,
            });
            continue;
        }
        if board.unreadable_ledger_lines > 0 {
            out.push(Finding {
                component: "hud".into(),
                severity: Severity::Attention,
                summary: format!(
                    "hud board {}: {} ledger line(s) this build cannot read",
                    board.id, board.unreadable_ledger_lines
                ),
                detail: "skipped on read; due-ness and status ignore them".into(),
                remedy: None,
            });
        }
        for loader in &board.loaders {
            if let Some(why) = &loader.dataset_error {
                out.push(Finding {
                    component: "hud".into(),
                    severity: Severity::Broken,
                    summary: format!(
                        "hud {}/{}: the dataset file cannot be read",
                        board.id, loader.name
                    ),
                    detail: why.clone(),
                    remedy: Some(refresh(&board.id)),
                });
                continue;
            }
            let last = loader.last.as_ref().map(|e| &e.event);
            match last {
                Some(Event::Refused { reason, .. }) | Some(Event::Failed { reason, .. }) => {
                    let verb = if matches!(last, Some(Event::Refused { .. })) {
                        "was refused"
                    } else {
                        "failed"
                    };
                    out.push(Finding {
                        component: "hud".into(),
                        severity: Severity::Broken,
                        summary: format!(
                            "hud {}/{}: the last refresh {verb} — the page shows older data",
                            board.id, loader.name
                        ),
                        detail: reason.clone(),
                        remedy: Some(refresh(&board.id)),
                    });
                }
                _ if loader.stale => out.push(Finding {
                    component: "hud".into(),
                    severity: Severity::Attention,
                    summary: format!(
                        "hud {}/{}: the dataset is older than two of its periods",
                        board.id, loader.name
                    ),
                    detail: match loader.generated_at {
                        Some(at) => format!("last produced {at}; is the refresh timer running?"),
                        None => {
                            "never produced since install; is the refresh timer running?".into()
                        }
                    },
                    remedy: Some(refresh(&board.id)),
                }),
                _ => {}
            }
        }
    }
    out
}

/// The host sampler refuses a sample it cannot read rather than recording
/// an idle machine (`system::collect`), so a sampler that has stopped is
/// silent everywhere but here: the host board's `now` loader just empties.
fn check_system_sampler(path: &Path, now: DateTime<Utc>) -> Vec<Finding> {
    if !path.exists() {
        return Vec::new();
    }
    let sample = Remedy {
        description: "take one host sample now and show it, or why it was refused".into(),
        argv: vec!["mecha".into(), "system".into(), "sample".into()],
        needs_terminal: false,
    };
    let stopped = |summary: &str, detail: String| Finding {
        component: "system".into(),
        severity: Severity::Attention,
        summary: summary.into(),
        detail,
        remedy: Some(sample.clone()),
    };
    match crate::system::last_written(path) {
        Err(e) => vec![Finding::unreadable("system", "system/series.sqlite", e)],
        Ok(None) => vec![stopped(
            "system sampler has not written a minute yet",
            "the store holds no minute yet; is mecha-system-sample.timer running?".into(),
        )],
        Ok(Some(at)) if now - at > chrono::Duration::minutes(10) => vec![stopped(
            "system sampler has not written for ten minutes",
            format!(
            "last minute {at}; is mecha-system-sample.timer running? `journalctl --user -u mecha-system-sample` says why a sample was refused"
        ))],
        Ok(Some(_)) => Vec::new(),
    }
}

/// How old the newest copy of agent memory may be. The shipped timer makes one
/// a night, so this is a missed night and never a late one.
pub const MEMORY_BACKUP_STALE_AFTER: chrono::Duration = chrono::Duration::hours(36);

/// The owner never watches a backup run, so one that stopped is said here.
/// Nothing is said of a home without a store, or by a build that cannot open
/// one and so could not make the copy it would be asking for.
fn check_memory_backups(home: &Path, now: DateTime<Utc>) -> Vec<Finding> {
    use crate::memory_home::{self, Store};
    if !memory_home::BUILT {
        return Vec::new();
    }
    // A backup refuses a store that is not whole, so it must not be the fix
    // offered for one.
    let broken = match memory_home::store(home) {
        Store::Absent => return Vec::new(),
        Store::Whole => None,
        Store::Partial => Some(("is incomplete", memory_home::REPAIR)),
        Store::Unreadable => Some(("cannot be read", memory_home::READABLE)),
    };
    if let Some((what, fix)) = broken {
        return vec![Finding {
            component: "memory".into(),
            severity: Severity::Attention,
            summary: format!("agent memory {what}, so it is not being backed up"),
            detail: fix.into(),
            remedy: None,
        }];
    }
    let kept = match memory_home::backups(home) {
        Ok(kept) => kept,
        Err(e) => return vec![Finding::unreadable("memory", "memory-backups/", e)],
    };
    let summary = match kept.last() {
        None => "agent memory has no backup".to_string(),
        // Either way: one dated ahead of the clock says nothing of tonight's.
        Some(last) if (now - last.at).abs() > MEMORY_BACKUP_STALE_AFTER => format!(
            "agent memory was last backed up on {}",
            last.at.format("%Y-%m-%d %H:%MZ")
        ),
        Some(_) => return Vec::new(),
    };
    vec![Finding {
        component: "memory".into(),
        severity: Severity::Attention,
        summary,
        detail: "is mecha-memory-backup.timer running? `journalctl --user -u \
                 mecha-memory-backup` says why a copy was not made"
            .into(),
        remedy: Some(Remedy {
            description: "copy agent memory now, and check that the copy opens".into(),
            argv: memory_home::BACKUP_COMMAND
                .split(' ')
                .map(String::from)
                .collect(),
            needs_terminal: false,
        }),
    }]
}

/// A charter that fails to load degrades every run to un-chartered with
/// nothing but a stderr line the TUI's alternate screen covers for the whole
/// session (`setup.rs::prepare_tools`) — the same discovery gap `mecha
/// skills` exists to close for a bad `SKILL.md`, with no `/charter` modal yet
/// to close it here. `Charter::load` is read-only and creates nothing, so
/// calling it directly is safe under doctor's own rule against healing what
/// it is about to report.
fn check_charter(path: &Path) -> Vec<Finding> {
    // `exists()`, not `is_file()`: the latter also reads false for a
    // directory sitting at this path or a broken symlink, which would
    // silently report a broken charter as "nothing written yet" instead of
    // falling through to `Charter::load` below and getting a real `Err` —
    // `read_to_string` on a directory fails with its own I/O error rather
    // than `NotFound`, so `Charter::load` already tells the two apart
    // correctly once it's actually called.
    if !path.exists() {
        return Vec::new();
    }
    let remedy = |description: &str| {
        Some(Remedy {
            description: description.to_string(),
            argv: vec!["mecha".to_string(), "charter".to_string()],
            needs_terminal: false,
        })
    };
    match crate::charter::Charter::load(path) {
        Err(e) => vec![Finding {
            component: "charter".to_string(),
            severity: Severity::Broken,
            summary: "charter did not load".to_string(),
            detail: format!(
                "{}: {e:#} — every run is proceeding un-chartered",
                path.display()
            ),
            remedy: remedy("see the parse error and fix charter.toml"),
        }],
        // Loads and is usable, but costs more of the cached prefix than
        // argued — a warning, not a failure: it still rides in every prompt
        // exactly as authored, the same "warns and still loads" shape
        // `over_budget_domains` gives the learned-rules cap.
        Ok(charter) if charter.over_budget() => vec![Finding {
            component: "charter".to_string(),
            severity: Severity::Attention,
            summary: "charter is over its character budget".to_string(),
            detail: format!(
                "{} is {} characters, over the {}-character budget",
                path.display(),
                charter.char_count(),
                crate::charter::CHARTER_CHAR_BUDGET,
            ),
            remedy: remedy("review the charter and trim it"),
        }],
        // A file that exists and parses *cleanly* to zero lines is an
        // authoring mistake by construction — nobody writes an empty charter
        // on purpose — and otherwise indistinguishable from never having
        // written one at all: `load` returns `Ok`, `prompt_block` returns
        // `None`, and `prepare_tools` prints nothing. This is not the
        // typo'd-table-name case: `RawCharter` denies unknown fields, so
        // `[[lines]]` instead of `[[line]]` is a load error and reaches the
        // `Err` arm above, not this one. What lands here is a file that is
        // empty, or holds only comments.
        Ok(charter) if charter.is_empty() => vec![Finding {
            component: "charter".to_string(),
            severity: Severity::Attention,
            summary: "charter file exists but has no lines".to_string(),
            detail: format!(
                "{} parsed cleanly with zero `[[line]]` entries — nothing from it \
                 rides in any prompt",
                path.display()
            ),
            remedy: remedy("see what's actually in the charter file"),
        }],
        Ok(_) => Vec::new(),
    }
}

/// A delete that did not finish (`crate::forget`): the transcript is set
/// aside, unlisted, and still holds the whole conversation the owner asked
/// to be rid of. Broken, not attention — it is a promise half-kept, and the
/// remedy is the same command run again.
fn check_unfinished_forgets(sessions: &Path) -> Vec<Finding> {
    let unfinished = match crate::forget::unfinished(sessions) {
        Ok(ids) => ids,
        Err(e) => {
            return vec![Finding::unreadable(
                "sessions",
                "the session store",
                format!("{e:#}"),
            )]
        }
    };
    unfinished
        .into_iter()
        .map(|id| Finding {
            component: "sessions".into(),
            severity: Severity::Broken,
            summary: format!("conversation {id} is only partly deleted"),
            detail: "a delete stopped before every store answered; the transcript is set \
                     aside and still holds the conversation"
                .into(),
            remedy: Some(Remedy {
                description: "finish the delete".into(),
                argv: vec![
                    "mecha".into(),
                    "sessions".into(),
                    "delete".into(),
                    id.clone(),
                    "--yes".into(),
                ],
                needs_terminal: false,
            }),
        })
        .collect()
}

/// Report population-level run quality: the signals that are invisible in any
/// single run and obvious across a few hundred.
///
/// Split by model, because a corpus spanning two has no single rate worth
/// quoting — the blend is true and useless, and a threshold on it fires for
/// the wrong model. Silent until there is enough of one model to say
/// anything, which is the same rule as everywhere else here: unknown is not a
/// finding.
fn check_runs(sessions: &Path, charter: Option<&crate::charter::Charter>) -> Vec<Finding> {
    use crate::runlog::{Corpus, Scan};

    let mut out = Vec::new();
    if !sessions.is_dir() {
        return out;
    }
    let corpus = match Corpus::scan(
        sessions,
        &Scan {
            max_sessions: Some(RUNS_WINDOW),
            since: None,
            // Every workspace: doctor reports the machine's health, and
            // health is not scoped to one job.
            workspace: None,
            kind: None,
            include_tests: false,
            // As the other readers: admitted in a trial home, hidden elsewhere.
            include_experiments: crate::experiment::in_experiment_home(),
            // A driven run is another agent pushing the harness to fail on
            // purpose: its failures are the driver's ledger, not the
            // machine's distress (`DRIVER-DESIGN.md` D1).
            include_driven: false,
        },
    ) {
        Ok(c) => c,
        Err(e) => {
            out.push(Finding::unreadable(
                "runs",
                "the session store",
                format!("{}: {e}", sessions.display()),
            ));
            return out;
        }
    };

    // Per-file rot, not the store-level failure above: every reader over
    // this store is best-effort by design (`Session::list` skips a
    // headerless file, `Corpus::scan` a torn body), which is right for the
    // readers and wrong as a *diagnosis* — a store losing one transcript at
    // a time was invisible from every surface at once. Doctor is the one
    // reader whose job is the store itself.
    if corpus.unreadable > 0 {
        out.push(Finding::unreadable(
            "runs",
            &format!("{} transcript(s) in the session store", corpus.unreadable),
            // Precise about what the counter can actually see: both
            // increments are a file that could not be read or carries no
            // session header — `Session::read` and `outcomes_attributed`
            // skip malformed *lines* without erroring, so line-level rot
            // inside a readable transcript is deliberately not claimed here.
            format!(
                "{}: files with a .jsonl extension that could not be read \
                 or carry no session header; every reader silently skips them",
                sessions.display()
            ),
        ));
    }

    // The run check reads the store with smoke tests excluded, like every
    // corpus reader now does — and it is the one reader whose job is the
    // store itself, so a window dominated by smoke tests must not read as
    // "runs are healthy" on a denominator nobody was told shrank (found on
    // review). Reported only when the tests outnumber what was read: a
    // handful beside real use is the mark working, not a finding.
    if corpus.hidden_tests > corpus.sessions_read {
        out.push(Finding {
            component: "runs".into(),
            severity: Severity::Attention,
            summary: format!(
                "the run check is reading {} real session(s) beside {} smoke-test session(s) it hid",
                corpus.sessions_read, corpus.hidden_tests
            ),
            detail: format!(
                "{}: sessions recorded with MECHA_SESSION_KIND=test are excluded from every \
                 corpus readout by default, so the rates below describe the few real runs, \
                 not the store; `--include-tests` shows the rest",
                sessions.display()
            ),
            remedy: Some(Remedy {
                description: "read the run-quality summary with the smoke tests shown".into(),
                argv: vec![
                    "mecha".into(),
                    "sessions".into(),
                    "health".into(),
                    "--include-tests".into(),
                ],
                needs_terminal: false,
            }),
        });
    }
    // The same guard for driven runs (`DRIVER-DESIGN.md` D1), its own
    // finding because its remedy differs: `--include-tests` does not show a
    // driven row, and `--kind driven` is the only way in (review of #848).
    if corpus.hidden_driven > corpus.sessions_read {
        out.push(Finding {
            component: "runs".into(),
            severity: Severity::Attention,
            summary: format!(
                "the run check is reading {} real session(s) beside {} driven session(s) it hid",
                corpus.sessions_read, corpus.hidden_driven
            ),
            detail: format!(
                "{}: sessions recorded with MECHA_SESSION_KIND=driven are another agent's runs \
                 on real work, excluded from every corpus readout by default, so the rates \
                 below describe the few owner runs, not the store; `--kind driven` reads the rest",
                sessions.display()
            ),
            remedy: Some(Remedy {
                description: "read the run-quality summary of the driven runs".into(),
                argv: vec![
                    "mecha".into(),
                    "sessions".into(),
                    "health".into(),
                    "--kind".into(),
                    "driven".into(),
                ],
                needs_terminal: false,
            }),
        });
    }

    if let Some(charter) = charter {
        out.extend(check_sensor_saturation(&corpus, charter));
        out.extend(check_intervention_rate(&corpus, charter));
    }

    let remedy = |what: &str| {
        Some(Remedy {
            description: format!("read the run-quality summary ({what})"),
            argv: vec![
                "mecha".into(),
                "sessions".into(),
                "health".into(),
                "--days".into(),
                "30".into(),
            ],
            needs_terminal: false,
        })
    };

    for (model, runs) in corpus.by_model() {
        if runs.len() < RUNS_MIN {
            continue;
        }
        let n = runs.len();

        if let Some(rate) = runs.rate_of(|r| r.stats.ended_on_failed_call) {
            if rate >= ENDED_ON_FAILURE_RATE {
                out.push(Finding {
                    component: "runs".to_string(),
                    severity: Severity::Attention,
                    summary: format!(
                        "{:.0}% of `{model}` runs finished on a failed tool call",
                        rate * 100.0
                    ),
                    detail: format!(
                        "{} of {n} recent run(s). The model stopped of its own accord with its last call failed, and the answer it wrote may report success over it — which nothing in the text or the stop reason can show.",
                        runs.ended_on_failed_call()
                    ),
                    remedy: remedy("which runs, and what failed"),
                });
            }
        }

        if let Some(rate) = runs.tool_error_rate() {
            // The sibling trigger check states the rule this one omitted: a
            // rate over three calls is noise. Twenty conversational runs that
            // made four calls between them must not raise a finding because
            // one of them errored.
            if rate >= TOOL_ERROR_RATE && runs.tool_calls() >= RUNS_MIN_CALLS {
                out.push(Finding {
                    component: "runs".to_string(),
                    severity: Severity::Attention,
                    summary: format!(
                        "`{model}` runs fail {:.0}% of their tool calls",
                        rate * 100.0
                    ),
                    detail: format!(
                        "{} of {} call(s) across {n} run(s) were refused by the environment. Errors are how a run learns where it is, so some are healthy — a quarter of them says something moved: a renamed path, a revoked grant, a tool whose schema the model keeps mis-filling.",
                        runs.tool_errors(),
                        runs.tool_calls()
                    ),
                    remedy: remedy("which tool, and how it failed"),
                });
            }
        }

        if let Some(rate) = runs.rate_of(|r| cut_short(&r.stats)) {
            if rate >= CUT_SHORT_RATE {
                let cut = runs.rows.iter().filter(|r| cut_short(&r.stats)).count();
                out.push(Finding {
                    component: "runs".to_string(),
                    severity: Severity::Attention,
                    summary: format!(
                        "the harness cut {:.0}% of `{model}` runs short",
                        rate * 100.0
                    ),
                    detail: format!(
                        "{cut} of {n} recent run(s) hit a turn, token or cost ceiling, or tripped the loop guard. A budget that stops a quarter of runs is measuring the budget rather than the work — the answers are truncated and say so only in `stop_cause`. Cancellations are not counted here.",
                    ),
                    remedy: remedy("which ceiling, and how often"),
                });
            }
        }
    }
    out
}

// --- graph nightly silence --------------------------------------------------

/// The two daily jobs that keep the knowledge graph current, each of which
/// writes `<prefix>YYYYMMDD.log` on *every* run — a deferred night says so in
/// the log — so a day with no file means the script never started. That is
/// exactly the failure cron cannot report: no MTA, and the script's own
/// logging begins after the point where an exec failure kills it (measured
/// 2026-08-17, when a missing execute bit cost a night of vet and gossip and
/// nothing anywhere said so).
const GRAPH_NIGHTLIES: &[(&str, &str)] = &[
    ("nightly-", "the graph's own sweep (ingest, extract, decay)"),
    ("mecha-nightly-", "the mecha half (vet, precheck, gossip)"),
];

/// A consolidation this recent means the empty clean pool is a pass having
/// just consumed it, not evidence never arriving.
///
/// Two days: `learn` now runs per session, so a gap this long means nothing
/// has consolidated across many sessions — which is the starvation the check
/// next door exists to report.
const RECENT_CONSOLIDATION: chrono::Duration = chrono::Duration::hours(48);

/// Did any domain consolidate within `window`? Read from the store's own pass
/// log rather than inferred from rule timestamps: a pass that produced *no*
/// rules still consumed its reflections, and that is exactly the case an
/// inference from rule mtimes would miss.
///
/// "Consolidate" means **consumed reflections**. A retirement pass appends a
/// `LeapRun` too, with `reflexions_processed: 0` — and it runs nightly, so
/// without the filter a retirement was enough to suppress the starved-learner
/// finding for 48h while the pool sat exactly as unconsumed as before.
fn learned_within(root: &Path, now: DateTime<Utc>, window: chrono::Duration) -> bool {
    let Ok(text) = std::fs::read_to_string(root.join("runs.jsonl")) else {
        return false;
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["reflexions_processed"].as_u64().unwrap_or(0) > 0)
        .filter_map(|v| {
            v["created_at"]
                .as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        })
        .any(|t| now.signed_duration_since(t.with_timezone(&Utc)) < window)
}

/// Read a domain's learned rules **without constructing a store**.
///
/// `LearningStore::open` creates directories. Doctor reports on stores; it must not bring one into being,
/// or running the health check on a machine that has never learned anything
/// leaves a store behind that says it has.
///
/// **An absent file is an empty rule set, not an unknown one** — a domain that
/// has never consolidated has no learned rules, and that is a fact `accept`
/// acts on. `None` is reserved for a file that exists and cannot be read or
/// parsed, where the honest answer is that we do not know and must not claim
/// a proposal is unappliable.
fn read_learned_rules(root: &Path, domain: &str) -> Option<Vec<crate::learning::Rule>> {
    let path = root.join("rules").join(format!("{domain}.learned.toml"));
    if !path.exists() {
        return Some(Vec::new());
    }
    let text = std::fs::read_to_string(&path).ok()?;
    #[derive(serde::Deserialize)]
    struct File {
        #[serde(default)]
        rules: Vec<crate::learning::Rule>,
    }
    toml::from_str::<File>(&text).ok().map(|f| f.rules)
}

/// `proposals::accept`'s staleness test, restated: positional over every
/// rule, comparing `text` and `enabled`.
///
/// Duplicated rather than shared because `accept` lives in the CLI crate and
/// this is core — but it is a duplication with a test
/// (`the_stale_predicate_matches_accepts`) pinning the two together, since a
/// doctor that disagrees with the verb it recommends is worse than silence.
fn same_rules_as_accept(a: &[crate::learning::Rule], b: &[crate::learning::Rule]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.text == y.text && x.enabled == y.enabled)
}

/// A pending rule proposal older than this is a review nobody knows is due.
///
/// Two nights, deliberately: the nightly is daily, so one unreviewed pass is
/// ordinary and two is a pattern. Shorter would fire on every proposal staged
/// after the owner went to bed.
const STALE_PROPOSAL_AFTER: chrono::Duration = chrono::Duration::hours(48);

/// **The proposal queue stalling itself**, which is invisible from every
/// other angle.
///
/// Every proposal is a full rewrite measured against `rules_before`, and
/// `proposals accept` refuses one whose baseline has moved — so a second
/// pending proposal is not a second decision: accepting either makes the rest
/// unappliable. They also *claim* their reflections, which `learn` then skips,
/// so an unreviewed queue starves the very pass that would replace it.
///
/// On 2026-08-29 four had accumulated over six days holding 27 of 43
/// reflections, `learn` skipped every night for want of three free ones, and
/// `doctor` said nothing — the starved-learner check next door measures
/// *origin exclusion*, so review latency read exactly like a healthy loop.
/// "Nothing went wrong" and "nothing happened" are opposite findings and this
/// is the second, which is why it is a separate check rather than another
/// clause in that one.
fn check_proposal_review(root: &Path, sessions: &Path, now: DateTime<Utc>) -> Vec<Finding> {
    let mut out = Vec::new();
    // `accept`'s second refusal (ruling 4D): a proposal resting on a session
    // the owner marked can never apply, so it is paper like a moved
    // baseline — the same predicate, or this check calls it a review
    // awaiting the owner (review of #382). The marks and reflections are
    // read, never created; unreadable reads as unmarked here, and the
    // session store's own check reports the ledger.
    let withdrawn = crate::session::Marks::load(sessions)
        .map(|m| m.withdrawn_ids())
        .unwrap_or_default();
    let reflexions: Vec<crate::learning::Reflexion> = if withdrawn.is_empty() {
        Vec::new()
    } else {
        std::fs::read_to_string(root.join("reflections.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    };
    let dir = root.join("proposals");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        // No proposals directory is a store that has never staged one, not a
        // fault. An unreadable one *is* — but read_dir cannot tell us which
        // without a second syscall, and a missing directory is overwhelmingly
        // the common case on a young install.
        return out;
    };

    let mut pending: Vec<(String, DateTime<Utc>, usize, bool)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            out.push(Finding::unreadable(
                "learning",
                "a rule proposal",
                entry.path().display().to_string(),
            ));
            continue;
        };
        let Ok(p) = serde_json::from_str::<crate::learning::Proposal>(&text) else {
            continue;
        };
        if p.status != "pending" {
            continue;
        }
        let Ok(at) = DateTime::parse_from_rfc3339(&p.created_at) else {
            continue;
        };
        // Whether `accept` would still take it — and it must be the *same*
        // predicate, or doctor tells the owner to supersede something that
        // would have applied fine.
        //
        // Two things were wrong here. `LearningStore::open` is a **writing**
        // constructor (it creates `root` and `root/rules`), and a check that reports on a store must not
        // create one — the rule this module states two checks up about
        // `Charter::load`. And the comparison was an order-insensitive set of
        // *active* rule texts, where `accept`'s `same_rules` compares
        // positionally over every rule, `text` **and** `enabled` — so a
        // rewrite that reordered the same texts, or one that only flipped a
        // rule's `enabled`, read as unchanged here and as changed there.
        let unappliable = read_learned_rules(root, &p.domain)
            .map(|live| !same_rules_as_accept(&live, &p.rules_before))
            .unwrap_or(false)
            || !crate::learning::rests_on_marked(&p.reflexion_ids, &reflexions, &withdrawn)
                .is_empty();
        pending.push((
            p.id.clone(),
            at.with_timezone(&Utc),
            p.reflexion_ids.len(),
            unappliable,
        ));
    }

    if pending.is_empty() {
        return out;
    }
    pending.sort_by_key(|(_, at, _, _)| *at);

    let held: usize = pending.iter().map(|(_, _, n, _)| n).sum();
    let oldest = pending[0].1;
    let age = now.signed_duration_since(oldest);
    let unappliable: Vec<&str> = pending
        .iter()
        .filter(|(_, _, _, stale)| *stale)
        .map(|(id, _, _, _)| id.as_str())
        .collect();

    // Dead paper first: it needs no judgement, and its remedy is exact.
    if !unappliable.is_empty() {
        out.push(Finding {
            component: "learning".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} rule proposal(s) can no longer be applied — the live rules moved \
                 after they were measured, or they rest on a session you marked as an \
                 experiment",
                unappliable.len()
            ),
            detail: format!(
                "`proposals accept` refuses a proposal whose baseline has changed, so these \
                 are not decisions waiting on you — they are paper, and they still hold \
                 their reflections out of `learn`. Superseding releases that evidence \
                 *unconsumed*; rejecting would mark it processed and lose corrections you \
                 never ruled on. Affected: {}.",
                unappliable.join(", ")
            ),
            remedy: Some(Remedy {
                description: "release their reflections back to the pool".to_string(),
                argv: vec![
                    "mecha".into(),
                    "proposals".into(),
                    "supersede".into(),
                    "--stale".into(),
                ],
                needs_terminal: false,
            }),
        });
    }

    // Then latency, for whatever is genuinely still appliable.
    if age > STALE_PROPOSAL_AFTER && unappliable.len() < pending.len() {
        out.push(Finding {
            component: "learning".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} rule proposal(s) awaiting review, oldest {} day(s) — holding {held} \
                 reflection(s) out of `learn`",
                pending.len(),
                age.num_days().max(1),
            ),
            detail: "A pending proposal claims its reflections, and `learn` skips claimed \
                     ones — so an unreviewed queue starves the pass that would replace it, \
                     and every night reports success with nothing to show. Only one of \
                     several can ever be applied: each is a full rewrite measured against \
                     the rules that were live when it was staged."
                .to_string(),
            remedy: Some(Remedy {
                description: "read what is waiting".to_string(),
                argv: vec!["mecha".into(), "proposals".into()],
                needs_terminal: false,
            }),
        });
    }

    out
}

/// Below this many origin-excluded reflections, a learner that has not run is
/// a young install, not a starved one — the silence carries no information.
/// High on the doctor rule: a finding that fires on every fresh setup trains
/// the reader to skip the component it names.
const STARVED_LEARNER_MIN_EXCLUDED: usize = 10;

/// The learning store's `.git`, when one is left from before the store
/// stopped using git (2026-09-28). Nothing commits there any more, but its
/// history keeps every reflection and rule wording ever written — deleted
/// ones included.
///
/// **A note, not a finding.** Keeping or removing that history is a decision
/// the owner makes, not distress, and `mecha doctor` exits non-zero on any
/// finding — the `vouched_note` rule: a standing decision reported as a
/// finding keeps doctor red on every install that learned anything before
/// the cutover, including one whose owner chose to keep it. And never a
/// remedy, because doctor offers to *run* a remedy, and erasing history is
/// not something to be one keypress away.
pub fn legacy_learning_git(learning: &Path) -> Option<PathBuf> {
    let git = learning.join(".git");
    git.exists().then_some(git)
}

/// The starved learner: reflections keep arriving, the origin gate keeps
/// excluding them, and no batch ever reaches `learn`'s floor — so the rule
/// learner reports success every night and has produced nothing for weeks.
///
/// This is the null-run bug one layer up from the trigger version: every
/// stage exits 0, the ledger says `ok`, and the only evidence is a
/// distribution across a file nothing was reading. The check counts and
/// never judges the gate itself — the exclusions are the provenance design
/// working as specified — so the finding proposes a *decision*, not a
/// command: accept the rate, or change what evidence the loop can use. That
/// is why its remedy is the dry-run that shows the classifications, never
/// anything that loosens the gate.
fn check_learning(root: &Path, sessions: &Path, now: DateTime<Utc>) -> Vec<Finding> {
    let mut out = Vec::new();
    let path = root.join("reflections.jsonl");
    if !path.is_file() {
        return out;
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            out.push(Finding::unreadable(
                "learning",
                "the reflections archive",
                format!("{}: {e}", path.display()),
            ));
            return out;
        }
    };

    let mut total = 0usize;
    let mut excluded = 0usize;
    let mut newest_excluded: Option<DateTime<Utc>> = None;
    // Clean and unprocessed, and held back by D3's attribution (row 2e-3):
    // a data error, a gap, or no attribution at all. Counted apart from
    // `excluded`, whose remedy is about origin, and never silent: a pool
    // `learn` will never consume is "nothing happened" reported as
    // "nothing went wrong" unless something here says so (found on review).
    let mut withheld = 0usize;
    let mut newest_withheld: Option<DateTime<Utc>> = None;
    // Unprocessed reflections from a session the owner marked as an
    // experiment (ruling 4D): `learn` withdraws them (`Admission::Withdrawn`),
    // so they are never consumed. Counted in `waiting` they would read a
    // pool at the floor that never moves, which silences this finding the
    // way the two gates above once did (review of #382). The owner's own
    // act, like a drop, so not a cause of starvation either: named on the
    // line, never counted toward it. An unreadable ledger reads as no marks
    // here; `check_runs` reports it, since the session listing fails on it.
    let marks = crate::session::Marks::load(sessions).unwrap_or_default();
    let mut marked = 0usize;
    let newest = |slot: &mut Option<DateTime<Utc>>, at: &str| {
        if let Ok(t) = DateTime::parse_from_rfc3339(at) {
            let t = t.with_timezone(&Utc);
            if slot.is_none_or(|n| t > n) {
                *slot = Some(t);
            }
        }
    };
    // domain → clean unprocessed reflections. Kept as records rather than
    // a count because the floor `learn` applies is per *situation batch*
    // within a domain, not per domain: three reflections on three unrelated
    // tools read as a healthy pool by count while nothing is ever learned,
    // which is the incident `LEARN_MIN_REFLECTIONS` exists for, one level
    // down (found on review).
    let mut waiting: std::collections::BTreeMap<String, Vec<crate::learning::Reflexion>> =
        Default::default();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(r) = serde_json::from_str::<crate::learning::Reflexion>(line) else {
            // One torn line is not the archive; the counts below are still
            // a lower bound, which is the fail-quiet direction for a check
            // whose finding asks a person to make a decision.
            continue;
        };
        // `learn`'s order: the owner's drop first, then the mark. Withdrawn
        // from the total too, as from every reader.
        if r.dropped_at.is_none() && marks.withdrawn(&r.session_id) {
            if !r.is_processed {
                marked += 1;
            }
            continue;
        }
        total += 1;
        // `r.origin` is the miner's decision at write time, and the store is
        // append-only — `r.learnable()` is what `learn.rs` actually admits
        // today, re-derived rather than stored, on the same split
        // `Session::taint_timeline` makes about checkpoints. Reading
        // `r.origin` directly here disagreed with the gate on exactly the
        // records a harness-voice fix reclassifies: they would sit in
        // `waiting` forever (never marked processed, since `learn` skips
        // them), silently suppressing this very finding with the records
        // that caused the starvation.
        if r.learnable() {
            // `learn`'s attribution half too (D3, row 2e-3): a data error, a
            // gap or an unattributed correction is never mined, so counting
            // it as waiting would read a pool at the floor that `learn` will
            // never consolidate — this finding silenced by records that sit
            // unprocessed for good. Not counted as excluded either: that
            // count is the provenance gate's, and its remedy is about origin.
            if !r.is_processed {
                if r.attribution_admits() {
                    waiting.entry(r.domain.clone()).or_default().push(r);
                } else {
                    withheld += 1;
                    newest(&mut newest_withheld, &r.created_at);
                }
            }
        } else if r.dropped_at.is_none() {
            // `learnable()` checks the drop before it checks provenance, so
            // `!r.learnable()` alone cannot tell "the gate excluded this" from
            // "the owner refused this" — and `/learning`'s whole point is
            // letting the owner do the latter. Counting a drop as a provenance
            // exclusion would make dropping ten lessons the owner disagrees
            // with (the intended use of that key) both trip this finding and
            // report the refusal as the gate's doing, with a remedy
            // (`mecha reflect --dry-run`) that answers a question nobody
            // asked. Only what provenance itself blocked counts here.
            excluded += 1;
            newest(&mut newest_excluded, &r.created_at);
        }
    }

    let floor = crate::learning::LEARN_MIN_REFLECTIONS;
    // Count the same pools learn will see. Three tools can be one batch
    // at the floor, or three unrelated lessons still waiting.
    let batches: Vec<(String, crate::situation::Situation, usize)> = waiting
        .into_iter()
        .flat_map(|(domain, rs)| {
            crate::learning::batches_by_region(rs, floor)
                .into_iter()
                .map(move |(region, batch)| (domain.clone(), region, batch.len()))
        })
        .collect();
    if batches.iter().any(|(_, _, n)| *n >= floor) {
        return out;
    }
    // **A loop that just ran is the opposite of starved**, and without this
    // it reports starvation loudest immediately after succeeding: a
    // consolidation marks its reflections processed, so the clean pool it
    // leaves behind is *empty by construction* and every remaining exclusion
    // is suddenly the whole picture. Latent while `learn` staged proposals
    // and consumed nothing; live consolidation (2026-08-29) made it the
    // normal state. An empty pool after a pass is the pass working.
    if learned_within(root, now, RECENT_CONSOLIDATION) {
        return out;
    }
    // Held back by either gate: a pool withheld on attribution starves the
    // learner exactly as one excluded by origin does.
    if excluded + withheld < STARVED_LEARNER_MIN_EXCLUDED {
        return out;
    }
    // A loop nothing has fed for a month is dormant, not starved — the
    // distinction matters because the remedy for dormant is elsewhere
    // (triggers, reflect itself), and this finding must not shadow it.
    let alive = [newest_excluded, newest_withheld]
        .into_iter()
        .flatten()
        .any(|t| now.signed_duration_since(t).num_days() <= 30);
    if !alive {
        return out;
    }

    let pool = if batches.is_empty() {
        "none clean and unprocessed".to_string()
    } else {
        batches
            .iter()
            .map(|(d, region, n)| format!("{d} [{}] {n}/{floor}", region.describe()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let held = if withheld == 0 {
        String::new()
    } else {
        format!(" and {withheld} withheld on attribution")
    } + &if marked == 0 {
        String::new()
    } else {
        format!(" ({marked} more withdrawn by your experiment marks)")
    };
    // Each half of the detail is said only when its cause is present: with
    // nothing excluded by origin there are no excluded records to read and
    // no evidence mix to change, and a detail that led with them would name
    // the wrong cause and the wrong action (found on review).
    let why_excluded = if excluded == 0 {
        None
    } else {
        Some(format!(
            "The provenance gate keeps excluding — the gate working as designed, every \
             night, with nothing downstream to show for it. The {excluded} excluded \
             record(s) stay readable in {} — some are third-party evidence the gate held \
             back, some may be mecha's own words correctly kept out of a feedback loop; the \
             decision this proposes is yours, not a command's: read what got excluded, and \
             change what evidence the loop may consolidate if the mix looks wrong.",
            path.display()
        ))
    };
    let why_withheld = if withheld == 0 {
        None
    } else {
        Some(format!(
            "{withheld} clean reflection(s) are held back by the attribution gate: a data \
             error, a gap, or no attribution at all — every reflection mined before \
             corrections were attributed is unknown, and so is one whose reply named no \
             fact either way. `mecha reflections` says which each is; editing a lesson into \
             your own words admits it."
        ))
    };
    // The remedy follows the larger half: the dry run shows how new
    // interventions classify by origin, and says nothing about attribution,
    // which needs the reflector's answer.
    let remedy = if withheld > excluded {
        Remedy {
            description: "see why each clean reflection is held back — doctor never loosens \
                          the gate"
                .to_string(),
            argv: vec!["mecha".into(), "reflections".into()],
            needs_terminal: false,
        }
    } else {
        Remedy {
            description: "see how new interventions classify — doctor never loosens the gate"
                .to_string(),
            argv: vec!["mecha".into(), "reflect".into(), "--dry-run".into()],
            needs_terminal: false,
        }
    };
    out.push(Finding {
        component: "learning".to_string(),
        severity: Severity::Attention,
        summary: format!(
            "the rule learner is starved: {excluded} of {total} reflections excluded by \
             origin{held}, and no situation batch reaches the learn floor of {floor}"
        ),
        detail: std::iter::once(format!(
            "reflect keeps mining, and nothing it mines reaches a rule. Clean pool: {pool}."
        ))
        .chain(why_excluded)
        .chain(why_withheld)
        .collect::<Vec<_>>()
        .join(" "),
        remedy: Some(remedy),
    });
    out
}

/// A rule change a crash interrupted, and one recovery set aside
/// (`LearningStore::commit_rules`, `resume_interrupted`). A commit in flight
/// lasts milliseconds with no model call in it, so one older than a minute
/// was interrupted.
fn check_rule_commits(root: &Path, now: DateTime<Utc>) -> Vec<Finding> {
    let mut out = Vec::new();
    let pending = root.join(crate::learning::COMMIT_FILE);
    if let Ok(meta) = std::fs::metadata(&pending) {
        let written = meta.modified().ok().map(DateTime::<Utc>::from);
        if written.is_none_or(|t| now - t > chrono::Duration::minutes(1)) {
            out.push(Finding {
                component: "learning".to_string(),
                severity: Severity::Attention,
                summary: "a rule change was interrupted part-way".to_string(),
                detail: format!(
                    "{} records a change to the learned rules that did not finish. The \
                     next writer to the rules or proposals (`mecha learn`, which the \
                     nightly pass runs, or an owner verb) finishes it first, or sets it \
                     aside if the live rules have moved since.",
                    pending.display()
                ),
                remedy: None,
            });
        }
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    let mut aside: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            n.starts_with(crate::learning::UNFINISHED_COMMIT_PREFIX) && n.ends_with(".json")
        })
        .collect();
    aside.sort();
    if !aside.is_empty() {
        out.push(Finding {
            component: "learning".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "{} interrupted rule change(s) were set aside rather than finished",
                aside.len()
            ),
            detail: format!(
                "Either the live rules matched neither state the record names when \
                 recovery ran, or the record could not be read. So what landed cannot be \
                 told from here. The change's rules may be live underneath a later edit, and \
                 its reflections, left unmarked, may be argued again against their own \
                 result. Compare each record with `rules/<domain>.learned.toml`, then delete \
                 it: {}.",
                aside
                    .iter()
                    .map(|n| root.join(n).display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            remedy: None,
        });
    }
    out
}

/// An accepted harness override file left on disk. The override layer was
/// removed on 2026-12-14 and the file is left where it was, so the settings
/// in it stopped applying with nothing to say so. Its presence is the whole
/// finding: the file is never opened, and nothing in it is shown.
fn check_harness_overrides(root: &Path) -> Vec<Finding> {
    let path = root.join("harness").join("overrides.toml");
    if !path.is_file() {
        return Vec::new();
    }
    vec![Finding {
        component: "learning".to_string(),
        severity: Severity::Attention,
        summary: "an accepted harness override file is still on disk and is no longer read \
                  (the override layer was removed on 2026-12-14); the settings in it \
                  stopped applying"
            .to_string(),
        detail: format!(
            "{} held the config changes `mecha harness accept` applied beneath every \
             config file. No build reads it now. Move any setting you still want into \
             `config.toml`, then delete the file.",
            path.display()
        ),
        remedy: None,
    }]
}

/// A rules file that does not parse (D1, `docs/LEARNING-STORE-RESEARCH.md`
/// §7). The consequence differs by author, and so does the finding:
/// - the owner's `*.user.toml` stops every run start, so it is broken;
/// - a machine-written `*.learned.toml` is skipped, so runs go on without
///   those rules, which is quiet by construction and why it is said here.
fn check_rule_files(root: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root.join("rules")) else {
        return out;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (domain, user) = if let Some(d) = name.strip_suffix(".user.toml") {
            (d.to_string(), true)
        } else if let Some(d) = name.strip_suffix(".learned.toml") {
            (d.to_string(), false)
        } else {
            continue;
        };
        let error = match std::fs::read_to_string(&path) {
            Ok(text) => match crate::learning::parse_rules_file(&text) {
                Ok(_) => continue,
                Err(e) => format!("{e:#}"),
            },
            Err(e) => e.to_string(),
        };
        // What stops, or goes on without them, depends on who reads the
        // domain: every run, one pass, or nothing at all. Say which, never a
        // consequence the domain does not have (`PASS_DOMAINS`' ruling: a
        // permanent false positive is where a real one hides).
        let reader = if crate::learning::RUN_DOMAINS.contains(&domain.as_str()) {
            Some((
                "every run refuses to start",
                "runs are going on without them",
            ))
        } else if crate::learning::PASS_DOMAINS.contains(&domain.as_str()) {
            Some((
                "`mecha mail classify` refuses to run",
                "the mail classifier is going on without them",
            ))
        } else {
            None
        };
        let Some((stops, without)) = reader else {
            out.push(Finding {
                component: "learning".to_string(),
                severity: Severity::Attention,
                summary: format!(
                    "`{name}` does not parse, and no run or pass reads `{domain}` rules"
                ),
                detail: format!(
                    "{}: {error}. Nothing stops over it, and nothing would load it if it \
                     parsed: check the filename against the routed domains ({}).",
                    path.display(),
                    crate::learning::routed_domains().join(", ")
                ),
                remedy: None,
            });
            continue;
        };
        out.push(if user {
            Finding {
                component: "learning".to_string(),
                severity: Severity::Broken,
                summary: format!("your `{domain}` rules do not parse — {stops}"),
                detail: format!("{}: {error}", path.display()),
                remedy: Some(Remedy {
                    description: "edit them with a parse check before the save".to_string(),
                    argv: vec![
                        "mecha".into(),
                        "rules".into(),
                        "edit".into(),
                        "--user".into(),
                        "--domain".into(),
                        domain,
                    ],
                    needs_terminal: true,
                }),
            }
        } else {
            Finding {
                component: "learning".to_string(),
                severity: Severity::Attention,
                summary: format!("learned `{domain}` rules do not parse — {without}"),
                detail: format!(
                    "{}: {error}. Each read that renders a prompt skips this file (a run \
                     records its rule set as unknown), and `mecha learn` will not \
                     consolidate over it. Fix it by hand, or remove it to start the \
                     domain's learned rules afresh.",
                    path.display()
                ),
                remedy: None,
            }
        });
    }
    out
}

/// Scan `<graph store>/logs` for each nightly family's newest dated log.
///
/// Quiet when the store, the logs directory, or a family has never existed —
/// absence is "not installed", which is not a finding. The bar is "newer than
/// the day before yesterday": today's file legitimately does not exist before
/// that job's cron slot, so yesterday's is the newest a healthy quiet morning
/// can show.
fn check_graph_nightly(store: &Path, now: DateTime<Utc>) -> Vec<Finding> {
    let mut out = Vec::new();
    let logs = store.join("logs");
    if !logs.is_dir() {
        return out;
    }
    let names: Vec<String> = match std::fs::read_dir(&logs) {
        Ok(entries) => entries
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .collect(),
        Err(e) => {
            out.push(Finding::unreadable(
                "graph",
                "the graph nightly logs",
                format!("{}: {e}", logs.display()),
            ));
            return out;
        }
    };

    for (prefix, what) in GRAPH_NIGHTLIES {
        let newest = names
            .iter()
            .filter_map(|n| {
                n.strip_prefix(prefix)?
                    .strip_suffix(".log")
                    .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y%m%d").ok())
            })
            .max();
        // Never ran at all: indistinguishable from "this half is not set up",
        // and a doctor that guesses teaches people to ignore it.
        let Some(newest) = newest else { continue };
        let days_quiet = (now.date_naive() - newest).num_days();
        if days_quiet > 1 {
            out.push(Finding {
                component: "graph".to_string(),
                severity: Severity::Attention,
                summary: format!(
                    "the graph nightly ({}) has not run for {days_quiet} days",
                    prefix.trim_end_matches('-'),
                ),
                detail: format!(
                    "{what} last wrote {}{}.log under {}; it logs every \
                     run including deferred ones, so a missing day means the \
                     script never started — cron reports that nowhere",
                    prefix,
                    newest.format("%Y%m%d"),
                    logs.display(),
                ),
                remedy: Some(Remedy {
                    description: "list the cron entries that fire the graph nightlies, \
                                  then run the silent one by hand and read its error"
                        .to_string(),
                    argv: vec!["crontab".into(), "-l".into()],
                    needs_terminal: false,
                }),
            });
        }
    }
    out
}

// --- shared helpers ---------------------------------------------------------

/// The age of an RFC 3339 stamp, or `None` when it does not parse — unknown
/// must never masquerade as old (or as fresh).
fn age_of(stamp: &str, now: DateTime<Utc>) -> Option<chrono::Duration> {
    DateTime::parse_from_rfc3339(stamp)
        .ok()
        .map(|at| now - at.with_timezone(&Utc))
}

// --- charter sensors, read back off the recorded runs -----------------------

/// A sensored line that has read past its setpoint on each of the last
/// [`crate::reading::SATURATED_AFTER_RUNS`] recorded runs
/// (`docs/GOAL-SYSTEM-DESIGN.md` §11.1, containment 5's second guard).
///
/// Either the debt is real — in which case the store's own finding above
/// names the item — or the setpoint is tighter than the line means, and a
/// reading that is always past its setpoint is the constant the sensor
/// exists to replace. Doctor cannot tell which; it says both. The streak
/// counts only rows that read the *same* sensor — same line, same kind,
/// same setpoint spelling — so an edited setpoint starts a fresh streak,
/// and skips rows whose reading says nothing either way (`Unread`,
/// `Deferred`, or a row from before the field).
fn check_sensor_saturation(
    corpus: &crate::runlog::Corpus,
    charter: &crate::charter::Charter,
) -> Vec<Finding> {
    use crate::reading::SATURATED_AFTER_RUNS;
    let mut rows: Vec<&crate::runlog::RunRow> = corpus
        .rows
        .iter()
        .filter(|r| {
            r.stats
                .homeostat
                .as_ref()
                .is_some_and(|h| h.charter.is_some())
        })
        .collect();
    // Newest first. The corpus is session-newest-first with runs in order
    // inside a session, which is not quite the same thing.
    rows.sort_by(|a, b| b.started_at.cmp(&a.started_at).then(b.run.cmp(&a.run)));
    let readings = rows.iter().filter_map(|r| {
        r.stats
            .homeostat
            .as_ref()
            .and_then(|h| h.charter.as_deref())
    });
    // One finding per saturated line — S5's "reported once" — from the
    // same definition a run withdraws the line by (`reading::saturated`),
    // so the finding and the withdrawal cannot disagree about which line.
    crate::reading::saturated(charter, None, readings)
        .into_iter()
        .map(|s| Finding {
            component: "charter".to_string(),
            severity: Severity::Attention,
            summary: format!(
                "charter line `{}` has read past its {} setpoint on each of the last {} runs",
                s.line, s.setpoint, SATURATED_AFTER_RUNS
            ),
            detail: format!(
                "sensor `{}`: either what it watches has genuinely waited past {} that whole \
                 time — the store's own findings name the item, a stuck draft or one whose \
                 release failed — or the setpoint is tighter than the line means (an hour \
                 where you meant a day). A reading that is always past its setpoint is the \
                 constant the sensor exists to replace, so runs no longer see this line until \
                 it reads within its setpoint again.{}",
                s.kind.wire(),
                s.setpoint,
                saturated_items(s.items.as_ref()),
            ),
            remedy: Some(Remedy {
                description: "see each sensor's current reading beside its line".to_string(),
                argv: vec!["mecha".to_string(), "charter".to_string()],
                needs_terminal: false,
            }),
        })
        .collect()
}

/// The items behind a saturated line, as the newest saturated run recorded
/// them — the ids S5's finding names. Empty where that run recorded no
/// per-item reading (a row from before the field).
fn saturated_items(items: Option<&crate::reading::Items>) -> String {
    let Some(items) = items else {
        return String::new();
    };
    let mut out = format!(
        " As the newest of those runs read it, {} of {} item(s) sat past the setpoint",
        items.over, items.waiting
    );
    if !items.stale.is_empty() {
        let named: Vec<String> = items.stale.iter().map(|id| format!("`{id}`")).collect();
        out.push_str(&format!(": {}", named.join(", ")));
        let more = items.over.saturating_sub(items.stale.len() as u64);
        if more > 0 {
            out.push_str(&format!(" and {more} more"));
        }
    }
    out.push('.');
    out
}

/// The `intervention_rate` kind, read off the corpus the run check already
/// scanned and compared with the owner's setpoint — the one sensor kind
/// whose store is the session store, so its finding lives with the run
/// findings rather than with a store walker. Silent under [`RUNS_MIN`]
/// rows, like every rate here: a share of three runs is noise.
fn check_intervention_rate(
    corpus: &crate::runlog::Corpus,
    charter: &crate::charter::Charter,
) -> Vec<Finding> {
    let Some((crate::charter::Setpoint::Rate(max), text, line)) =
        owner_setpoint(Some(charter), crate::charter::SensorKind::InterventionRate)
    else {
        return Vec::new();
    };
    if corpus.len() < RUNS_MIN {
        return Vec::new();
    }
    let Some(rate) = corpus.intervention_rate() else {
        return Vec::new();
    };
    if rate <= max {
        return Vec::new();
    }
    vec![Finding {
        component: "runs".to_string(),
        severity: Severity::Attention,
        summary: format!(
            "you stepped into {:.0}% of the last {} runs, past the {text} setpoint on charter line `{line}`",
            rate * 100.0,
            corpus.len()
        ),
        detail: "counted as a stop by request on the run record — a denied call is not, \
                 because the record cannot tell your no from a policy's; steers, corrected \
                 follow-ups and edited drafts are not on it either, so this under-counts \
                 rather than guesses"
            .to_string(),
        remedy: Some(Remedy {
            description: "read what the owner has been stepping in on".to_string(),
            argv: vec![
                "mecha".to_string(),
                "reflect".to_string(),
                "--dry-run".to_string(),
            ],
            needs_terminal: false,
        }),
    }]
}

/// "49h ago", "3d ago", or the raw stamp when it does not parse.
fn render_age(now: DateTime<Utc>, stamp: &str) -> String {
    match age_of(stamp, now) {
        Some(age) if age >= chrono::Duration::days(2) => format!("{}d ago", age.num_days()),
        Some(age) if age >= chrono::Duration::hours(1) => format!("{}h ago", age.num_hours()),
        Some(age) => format!("{}m ago", age.num_minutes().max(0)),
        None => stamp.to_string(),
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod browser_image_tests {
    use super::*;
    use crate::browser::vm::Unready;

    /// Only an image not built is doctor's to name here, with the command
    /// that builds it; a wall refuses every start and says so there.
    #[test]
    fn a_stale_image_is_a_finding_with_its_command_and_a_wall_is_not() {
        let found = browser_image_findings(Some(Unready::Image("not built".into())));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].detail, "not built");
        assert_eq!(
            found[0].remedy.as_ref().unwrap().argv,
            ["mecha", "features", "enable", "browser"]
        );
        assert!(browser_image_findings(Some(Unready::Wall("no kernel".into()))).is_empty());
        let other = browser_image_findings(Some(Unready::Version("it says 1.8.0".into())));
        assert_eq!(other.len(), 1);
        assert!(other[0].summary.contains("goes without `browse`"));
        assert!(other[0].remedy.is_none());
        assert!(browser_image_findings(None).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_automatic_task_choices_reach_doctor() {
        let home = crate::testdir::TestDir::new("doctor-auto");
        std::fs::write(home.join("task-auto.json"), "{").unwrap();
        assert!(examine_with(&home, &MailStores::under(&home), Utc::now())
            .iter()
            .any(|f| f.detail.contains("task-auto.json")));
    }

    #[test]
    fn notification_log_distress_reaches_doctor_without_creating_a_store() {
        use crate::notification::{NotificationStore, CUT_BYTES};
        let home = crate::testdir::TestDir::new("doctor-bell");
        let root = NotificationStore::root_under(&home);
        let log = NotificationStore::at(&root).log_path();
        let findings = || {
            examine_with(&home, &MailStores::under(&home), Utc::now())
                .into_iter()
                .filter(|f| f.component == "notifications")
                .collect::<Vec<_>>()
        };
        assert!(findings().is_empty());
        assert!(!root.exists());
        std::fs::create_dir_all(&log).unwrap();
        assert_eq!(findings().len(), 1);
        std::fs::remove_dir(&log).unwrap();
        std::fs::write(&log, vec![b'{'; CUT_BYTES as usize]).unwrap();
        let got = findings();
        assert!(got.iter().any(|f| f.detail.contains("1 unreadable")));
        assert!(got
            .iter()
            .any(|f| f.summary.contains(&CUT_BYTES.to_string())));
    }

    /// No store is no finding, and neither is a proposal left waiting; a
    /// record that cannot be read is one, because it stops every new proposal.
    #[test]
    fn the_job_proposal_store_is_a_finding_only_when_it_cannot_be_read_whole() {
        let root = std::env::temp_dir().join(format!("mecha-doctor-jp-{}", uuid::Uuid::new_v4()));
        assert!(check_job_proposals(&root).is_empty());
        let store = crate::job_proposal::JobProposalStore::open(&root).unwrap();
        let now: DateTime<Utc> = "2026-12-07T12:00:00Z".parse().unwrap();
        let asked =
            crate::job_proposal::admit("j", "d", "p", "@daily", chrono_tz::UTC, now).unwrap();
        store
            .propose(asked, chrono_tz::UTC, "s", Default::default(), now)
            .unwrap();
        assert!(check_job_proposals(&root).is_empty());
        std::fs::write(root.join("torn.json"), "{").unwrap();
        let found = check_job_proposals(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].component, "proposed_jobs");
        assert!(found[0]
            .summary
            .contains("1 proposed job record could not be read"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_workflow_nobody_can_read_is_a_finding_that_names_its_file_only() {
        let dir = crate::testdir::TestDir::new("doctor-workflows");
        let root = dir.to_path_buf();
        assert!(check_workflows(&root).is_empty());
        let store = crate::workflow::WorkflowStore::at(&root);
        let now = Utc::now();
        store
            .create(crate::workflow::Workflow::new(
                "task-a".into(),
                "Pack".into(),
                root.clone(),
                now,
            ))
            .unwrap();
        assert!(check_workflows(&root).is_empty());
        std::fs::write(root.join("task-b.json"), r#"{"id":7,"title":"secret"}"#).unwrap();
        let found = check_workflows(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].component, "workflows");
        let said = format!("{:?}", found[0]);
        assert!(said.contains("task-b.json") && !said.contains("secret"));
    }

    /// The same for the proposed browses.
    #[test]
    fn a_browse_proposal_store_is_a_finding_only_when_it_cannot_be_read_whole() {
        let dir = crate::testdir::TestDir::new("doctor-browses");
        let root = dir.join("browse-proposals");
        assert!(check_browse_proposals(&root).is_empty());
        crate::browse_proposal::BrowseProposalStore::open(&root).unwrap();
        assert!(check_browse_proposals(&root).is_empty());
        std::fs::write(root.join("x.json"), "{").unwrap();
        assert_eq!(check_browse_proposals(&root).len(), 1);
    }

    /// FileVault off is a finding where the Mac's vault is installed, and
    /// nowhere else; a state that could not be read is one too.
    #[test]
    fn filevault_off_is_a_finding_only_where_the_vault_is_installed() {
        let on = || Ok::<_, String>("FileVault is On.".to_string());
        let off = || Ok::<_, String>("FileVault is Off.".to_string());
        assert!(check_filevault(true, on).is_empty());
        assert!(check_filevault(false, off).is_empty());
        let found = check_filevault(true, off);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].severity, Severity::Broken);
        assert!(
            found[0].detail.contains("FileVault is Off."),
            "{:?}",
            found[0]
        );
        // Unreadable is a finding, never a pass.
        let found = check_filevault(true, || Err("no fdesetup".to_string()));
        assert_eq!(found.len(), 1);
        assert!(found[0].detail.contains("no fdesetup"), "{:?}", found[0]);
    }

    /// No marks is no finding, and neither is a month that reads; a month
    /// whose file does not read is named, and the others are still read.
    #[test]
    fn a_month_of_marked_statements_that_does_not_read_is_named() {
        let home = std::env::temp_dir().join(format!("mecha-doctor-stmt-{}", uuid::Uuid::new_v4()));
        assert!(check_statements(&home).is_empty());
        let marks = crate::statement::Marks::under(&home);
        let month = |text: &str| crate::statement::Month::parse(text).unwrap();
        let mark = crate::statement::Mark {
            account: "work".into(),
            thread: "t-1".into(),
            message: "<m1@example.org>".into(),
            sha256: "a".repeat(64),
            marked_at: "2026-12-13T12:00:00Z".into(),
            vendors: vec!["acme-cloud".into()],
        };
        marks.add(month("2026-11"), mark.clone()).unwrap();
        marks.add(month("2026-12"), mark).unwrap();
        assert!(check_statements(&home).is_empty());

        let dir = home.join("statements");
        std::fs::write(dir.join("2026-12.json"), "{").unwrap();
        // Neither a month's file: a half-written one and a stranger's.
        std::fs::write(dir.join(".2026-10.json.new"), "{").unwrap();
        std::fs::write(dir.join("notes.json"), "{").unwrap();
        let found = check_statements(&home);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].component, "invoices");
        assert!(found[0].summary.contains("marked for 2026-12"), "{found:?}");
        assert!(found[0].detail.contains("2026-12.json"), "{found:?}");
        // The month that reads is still listed, oldest first.
        let months = marks.months().unwrap();
        assert_eq!(months.len(), 2);
        assert_eq!(months[0].0, month("2026-11"));
        assert!(months[0].1.is_ok() && months[1].1.is_err());

        // A directory that cannot be listed is one finding, not none.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, "a file where the directory goes").unwrap();
        let found = check_statements(&home);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].summary.contains("the marked card statements"));
        let _ = std::fs::remove_dir_all(home);
    }

    /// No store is no finding; an unreadable record is one, because it stops
    /// every new proposal; and a proposal undecided past its own time is
    /// named, while one still ahead of its time is not.
    #[test]
    fn the_follow_up_store_s_distress_is_named_and_its_absence_is_not() {
        let root = std::env::temp_dir().join(format!("mecha-doctor-fu-{}", uuid::Uuid::new_v4()));
        let now: DateTime<Utc> = "2026-11-18T12:00:00Z".parse().unwrap();
        assert!(check_followups(&root, now).is_empty());
        let store = crate::followup::FollowUpStore::open(&root).unwrap();
        let earlier = now - chrono::Duration::days(2);
        let late = store
            .propose(
                "check the build".into(),
                earlier + chrono::Duration::hours(1),
                "s",
                None,
                crate::agent::Taint::default(),
                earlier,
            )
            .unwrap();
        store
            .propose(
                "not yet".into(),
                now + chrono::Duration::hours(3),
                "s",
                None,
                crate::agent::Taint::default(),
                now,
            )
            .unwrap();
        let found = check_followups(&root, now);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].detail.contains(crate::followup::short(&late.id)));
        assert!(!found[0].detail.contains("not yet"));
        std::fs::write(root.join("broken.json"), "{").unwrap();
        let found = check_followups(&root, now);
        assert!(
            found
                .iter()
                .any(|f| f.summary.starts_with("store unreadable")),
            "{found:?}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A corrections file that is not there is a home that never used the
    /// feature; one with a line that cannot be read is a finding, and so is
    /// one that cannot be read at all.
    #[test]
    fn an_unreadable_corrections_line_or_file_is_a_finding_and_no_file_is_none() {
        let home = std::env::temp_dir().join(format!("mecha-doctor-{}", uuid::Uuid::new_v4()));
        assert!(check_corrections(&home).is_empty());
        let store = crate::attempts::Store::in_home(&home);
        std::fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        std::fs::write(store.path(), "not json\n").unwrap();
        let found = check_corrections(&home);
        assert_eq!(found.len(), 1);
        assert!(
            found[0].summary.starts_with("1 line(s)"),
            "{}",
            found[0].summary
        );
        // A directory where the file should be cannot be read at all.
        std::fs::remove_file(store.path()).unwrap();
        std::fs::create_dir_all(store.path()).unwrap();
        let found = check_corrections(&home);
        assert!(
            found[0].summary.starts_with("store unreadable"),
            "{}",
            found[0].summary
        );
        std::fs::remove_dir_all(home).unwrap();
    }

    /// The mail events log, the same three states: no file is silent, a
    /// line that cannot be read is a finding, and so is a file that cannot.
    #[test]
    fn an_unreadable_mail_events_line_or_file_is_a_finding_and_no_file_is_none() {
        let home = crate::testdir::TestDir::new("doctor-mail-events");
        assert!(check_mail_events(&home).is_empty());
        let store = crate::mail_events::Store::in_home(&home);
        store
            .append(&[crate::mail_events::Line::classified(
                "a", "t", "", "notify", "now",
            )])
            .unwrap();
        assert!(check_mail_events(&home).is_empty(), "a whole log is silent");
        let mut text = std::fs::read_to_string(store.path()).unwrap();
        text.push_str("not json\n");
        std::fs::write(store.path(), text).unwrap();
        let found = check_mail_events(&home);
        assert_eq!(found.len(), 1);
        assert!(found[0].summary.starts_with("1 line(s)"), "{found:?}");
        std::fs::remove_file(store.path()).unwrap();
        std::fs::create_dir_all(store.path()).unwrap();
        let found = check_mail_events(&home);
        assert!(
            found[0].summary.starts_with("store unreadable"),
            "{found:?}"
        );
    }

    /// Image learning on over a record that could name its model's picture
    /// half and does not is said, with the command that repairs it; a state
    /// no command repairs, and image learning off, is silent. A record this
    /// build cannot use is said whatever the switch.
    #[test]
    fn the_embedder_s_record_is_said_where_it_cannot_serve_what_is_switched_on() {
        use crate::embedder::{write_choice, EMBEDDINGGEMMA_2, HARRIER};
        let home = std::env::temp_dir().join(format!("mecha-doctor-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&home).unwrap();
        assert!(check_embedder(&home, Some(true)).is_empty(), "no record");
        write_choice(&home, &EMBEDDINGGEMMA_2, false).unwrap();
        assert!(check_embedder(&home, Some(false)).is_empty(), "off");
        assert!(
            check_embedder(&home, None).is_empty(),
            "a switch nobody read"
        );
        let found = check_embedder(&home, Some(true));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].component, "embeddings");
        assert_eq!(found[0].severity, Severity::Attention);
        assert_eq!(
            found[0].remedy.as_ref().unwrap().argv,
            ["mecha", "embedder", "use", "embeddinggemma-2"]
        );
        write_choice(&home, &EMBEDDINGGEMMA_2, true).unwrap();
        assert!(check_embedder(&home, Some(true)).is_empty(), "loaded");
        write_choice(&home, &HARRIER, false).unwrap();
        assert!(
            check_embedder(&home, Some(true)).is_empty(),
            "no picture half"
        );
        // A record naming no model this build knows: said with image
        // learning on, off, or unread behind a config that did not load,
        // since the launcher refuses it either way.
        std::fs::write(crate::embedder::record_path(&home), "EMBED_ID=retired\n").unwrap();
        for wanted in [Some(true), Some(false), None] {
            let found = check_embedder(&home, wanted);
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].severity, Severity::Broken);
            assert!(found[0].detail.contains("mecha embedder use"), "{found:?}");
        }
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// A server that said it cannot segment is a finding with why and since
    /// when; one that can, one never asked, and another server's answer are
    /// silent; a record that does not read is said, never taken for "can".
    #[test]
    fn an_image_server_that_cannot_segment_is_said() {
        use crate::imagegen::{
            segment_record, Segmenting, SEGMENT_MODEL, SEGMENT_NO_MODEL, SEGMENT_NO_NODE,
        };
        let home = std::env::temp_dir().join(format!("mecha-doctor-{}", uuid::Uuid::new_v4()));
        let record = segment_record(&home);
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        let here = "http://127.0.0.1:8188/";
        let now = DateTime::parse_from_rfc3339("2026-12-15T15:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert!(
            check_image_segmentation(&home, here, now).is_empty(),
            "no record"
        );
        let why = std::cell::Cell::new(SEGMENT_NO_MODEL);
        let write = |entries: &[(&str, bool)]| {
            let all: std::collections::BTreeMap<String, Segmenting> = entries
                .iter()
                .map(|(server, can)| {
                    (
                        server.to_string(),
                        Segmenting {
                            can: *can,
                            why: if *can { "" } else { why.get() }.to_string(),
                            since: "2026-12-12T14:00:00Z".to_string(),
                        },
                    )
                })
                .collect();
            std::fs::write(&record, serde_json::to_vec(&all).unwrap()).unwrap();
        };
        write(&[(here, true)]);
        assert!(
            check_image_segmentation(&home, here, now).is_empty(),
            "it can"
        );
        write(&[("http://127.0.0.1:9999/", false)]);
        assert!(
            check_image_segmentation(&home, here, now).is_empty(),
            "another server"
        );
        write(&[(here, false), ("http://127.0.0.1:9999/", true)]);
        let found = check_image_segmentation(&home, here, now);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].component, "image");
        assert_eq!(found[0].severity, Severity::Attention);
        assert!(found[0].remedy.is_none());
        // The age, never the raw stamp; and the checkpoint is what mends it.
        for part in [
            here,
            "first said so 3d ago",
            SEGMENT_NO_MODEL,
            SEGMENT_MODEL,
        ] {
            assert!(
                found[0].detail.contains(part),
                "{part}: {}",
                found[0].detail
            );
        }
        assert!(!found[0].detail.contains("2026-12-12T"), "{found:?}");
        // No node to load a checkpoint with: the checkpoint's folder is not
        // the advice.
        why.set(SEGMENT_NO_NODE);
        write(&[(here, false)]);
        let found = check_image_segmentation(&home, here, now);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].detail.contains("needs updating"), "{found:?}");
        assert!(!found[0].detail.contains(SEGMENT_MODEL), "{found:?}");
        // A reason this build does not know is said as written, with no
        // advice: neither mend is claimed for it.
        why.set("a reason from another build");
        write(&[(here, false)]);
        let found = check_image_segmentation(&home, here, now);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].detail.contains("a reason from another build"));
        assert!(!found[0].detail.contains("needs updating"), "{found:?}");
        assert!(!found[0].detail.contains(SEGMENT_MODEL), "{found:?}");
        std::fs::write(&record, "not json").unwrap();
        let found = check_image_segmentation(&home, here, now);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].summary.starts_with("store unreadable"));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// No image-learning store is no verdicts and no finding; a line that
    /// cannot be read, a pin the budget refused and a pin gone since are
    /// each a finding, counted apart; a store that cannot be read is one.
    #[test]
    fn the_image_learning_store_says_what_cannot_be_scored_and_no_store_is_none() {
        let home = std::env::temp_dir().join(format!("mecha-doctor-{}", uuid::Uuid::new_v4()));
        assert!(check_image_learning(&home).is_empty(), "no store yet");
        let store = crate::imagelearn::Store::in_home(&home);
        std::fs::create_dir_all(store.dir()).unwrap();
        let (kept, refused) = ("a".repeat(64), "b".repeat(64));
        std::fs::write(
            store.events_path(),
            format!(
                "not json\n\
                 {{\"sha\":\"{kept}\",\"surface\":\"chat\",\"chat\":\"c1\",\"kind\":\"up\",\
                 \"at\":\"2026-12-10T00:00:00Z\"}}\n\
                 {{\"sha\":\"{refused}\",\"surface\":\"chat\",\"chat\":\"c1\",\"kind\":\"down\",\
                 \"refused\":[\"{refused}\"],\"at\":\"2026-12-10T00:00:00Z\"}}\n"
            ),
        )
        .unwrap();
        let found = check_image_learning(&home);
        let summaries: Vec<&str> = found.iter().map(|f| f.summary.as_str()).collect();
        assert_eq!(summaries.len(), 3, "{summaries:?}");
        assert!(
            summaries[0].starts_with("1 line of the image verdicts"),
            "{summaries:?}"
        );
        assert!(
            summaries[1].starts_with("1 verdicted picture not kept"),
            "{summaries:?}"
        );
        assert!(
            summaries[2].starts_with("1 pinned picture gone"),
            "{summaries:?}"
        );
        // A directory where the record should be cannot be read at all.
        std::fs::remove_file(store.events_path()).unwrap();
        std::fs::create_dir_all(store.events_path()).unwrap();
        let found = check_image_learning(&home);
        assert_eq!(found.len(), 1);
        assert!(
            found[0].summary.starts_with("store unreadable"),
            "{}",
            found[0].summary
        );
        std::fs::remove_dir_all(home).unwrap();
    }
    use crate::agent::Taint;

    /// Every test's temporary home holds the mail crate's stores too, at the
    /// layout its fallbacks resolve to; the real ones are never read.
    fn examine(home: &Path, now: DateTime<Utc>) -> Vec<Finding> {
        examine_with(home, &MailStores::under(home), now)
    }
    use crate::outbox::{OutboxItem, OutboxKind};
    use serde_json::json;
    use std::path::PathBuf;

    /// Every way a LoRA entry is left out is a finding, the old file is
    /// named while it is read and once it is ignored, and a family whose
    /// server is not configured says nothing.
    #[test]
    fn a_left_out_lora_is_never_a_silent_one() {
        use crate::loras::{write_test_lora, H3_KEYS, QWEN_KEYS};
        let home = std::env::temp_dir()
            .join("mecha-doctor-test")
            .join(uuid::Uuid::new_v4().to_string());
        let folder = home.join("video-server-loras");
        std::fs::create_dir_all(&folder).unwrap();
        write_test_lora(&folder.join("wave.safetensors"), H3_KEYS);
        write_test_lora(&folder.join("liar.safetensors"), QWEN_KEYS);
        let old = home.join("video-loras.toml");
        std::fs::write(
            &old,
            "[[lora]]\nname = \"wave\"\nabout = \"a wave\"\nfile = \"wave.safetensors\"\n\
             [[lora]]\nname = \"liar\"\nabout = \"x\"\nfile = \"liar.safetensors\"\n\
             [[lora]]\nname = \"gone\"\nabout = \"x\"\nfile = \"gone.safetensors\"\n\
             [[lora]]\nname = \"bad\"\n",
        )
        .unwrap();
        let mut video = crate::videogen::VideoConfig {
            loras: Some(old.clone()),
            ..Default::default()
        };
        let summaries = |f: &[Finding]| f.iter().map(|f| f.summary.clone()).collect::<Vec<_>>();

        // No folders: one finding names the key, and the moved file is said.
        let f = check_loras(&home, None, Some(&video));
        let s = summaries(&f);
        assert!(
            s.contains(&"[video] loras_dir is not set".to_string()),
            "{s:?}"
        );
        assert!(
            s.contains(&"the LoRA registry has moved".to_string()),
            "{s:?}"
        );
        assert!(
            s.contains(&"1 LoRA entry was not read".to_string()),
            "{s:?}"
        );

        video.loras_dir = Some(vec![folder.clone()]);
        let f = check_loras(&home, None, Some(&video));
        let s = summaries(&f);
        assert!(
            s.contains(&"the LoRA `gone` has no file".to_string()),
            "{s:?}"
        );
        assert!(
            s.contains(&"the LoRA `liar` is left out".to_string()),
            "{s:?}"
        );
        assert!(!s.iter().any(|s| s.contains("`wave`")), "{s:?}");
        assert!(f.iter().all(|f| f.component == "loras"));

        // No `[video]`: the clip entries expect nothing, and say nothing.
        assert!(!summaries(&check_loras(&home, None, None))
            .iter()
            .any(|s| s.contains("`")));

        // The new file wins whole: the old one is named as ignored.
        std::fs::write(home.join(crate::loras::FILE), "[[lora]\n").unwrap();
        let s = summaries(&check_loras(&home, None, Some(&video)));
        assert!(
            s.contains(&"the old clip LoRA file is ignored".to_string()),
            "{s:?}"
        );
        assert!(
            s.contains(&"the LoRA registry does not read".to_string()),
            "{s:?}"
        );
        assert!(
            !s.contains(&"the LoRA registry has moved".to_string()),
            "{s:?}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A picture list that does not read, and a name a list holds that the
    /// registry lost, are each a finding naming the layer and the name: the
    /// picture's own result only counts them.
    #[test]
    fn a_picture_list_that_lost_its_entry_is_named() {
        use crate::loras::Layer;
        let home = std::env::temp_dir()
            .join("mecha-doctor-test")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(crate::loras::FILE),
            "[[lora]]\nname = \"paint\"\nabout = \"x\"\nmodel = \"qwen-image\"\nfile = \"p.safetensors\"\n",
        )
        .unwrap();
        let chat = crate::sampling::chat_path(&home);
        crate::sampling::set_chat_loras(&chat, &Layer::Set(vec!["paint".into(), "gone".into()]))
            .unwrap();
        let image = crate::imagegen::ImageConfig::default();
        let s: Vec<String> = check_loras(&home, Some(&image), None)
            .into_iter()
            .map(|f| f.summary)
            .collect();
        assert!(
            s.contains(&"the chat's picture settings lists the LoRA `gone`, which the registry no longer has".to_string()),
            "{s:?}"
        );
        assert!(!s.iter().any(|s| s.contains("`paint`, which")), "{s:?}");
        std::fs::write(&chat, "loras = 3\n").unwrap();
        let s: Vec<String> = check_loras(&home, Some(&image), None)
            .into_iter()
            .map(|f| f.summary)
            .collect();
        assert!(
            s.contains(
                &"the picture LoRA list of the chat's picture settings does not read".to_string()
            ),
            "{s:?}"
        );
        // A persona whose state.toml does not parse is damaged here as it is
        // at render, not the store's default (review of #751).
        crate::persona::create(
            &home.join("personas"),
            &crate::imagelib::Library::default(),
            crate::persona::NewPersona {
                name: "mara".into(),
                display: "Mara".into(),
                origin: crate::persona::Origin::Owner,
                ..Default::default()
            },
        )
        .unwrap();
        std::fs::write(home.join("personas/mara/state.toml"), "status = [\n").unwrap();
        let s: Vec<String> = check_loras(&home, Some(&image), None)
            .into_iter()
            .map(|f| f.summary)
            .collect();
        assert!(
            s.contains(&"the picture LoRA list of persona `mara` does not read".to_string()),
            "{s:?}"
        );
        // No image server configured: pictures expect nothing.
        assert!(check_loras(&home, None, None).is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A commit record older than any commit takes is an interrupted one; a
    /// fresh one is a pass in flight and says nothing.
    #[test]
    fn an_interrupted_rule_change_is_reported_and_one_in_flight_is_not() {
        let root = std::env::temp_dir()
            .join("mecha-doctor-test")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(crate::learning::COMMIT_FILE), "{}").unwrap();
        let now = Utc::now();
        assert!(check_rule_commits(&root, now).is_empty());
        let later = check_rule_commits(&root, now + chrono::Duration::minutes(5));
        assert_eq!(later.len(), 1, "{later:#?}");
        assert!(later[0].summary.contains("interrupted"));

        std::fs::remove_file(root.join(crate::learning::COMMIT_FILE)).unwrap();
        std::fs::write(
            root.join(format!(
                "{}20260929T060000.000Z.json",
                crate::learning::UNFINISHED_COMMIT_PREFIX
            )),
            "{}",
        )
        .unwrap();
        let aside = check_rule_commits(&root, now);
        assert_eq!(aside.len(), 1, "{aside:#?}");
        assert!(aside[0].summary.contains("set aside"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// The override layer is gone, so a file it left behind is said once,
    /// by path and never by content; an install without one hears nothing.
    #[test]
    fn a_leftover_override_file_is_reported_by_path_and_an_absent_one_is_not() {
        let root = std::env::temp_dir()
            .join("mecha-doctor-test")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(root.join("harness")).unwrap();
        assert!(check_harness_overrides(&root).is_empty(), "no file yet");

        let path = root.join("harness").join("overrides.toml");
        std::fs::write(&path, "[agent]\nmax_turns = 41\n").unwrap();
        let found = check_harness_overrides(&root);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].severity, Severity::Attention);
        assert_eq!(found[0].component, "learning");
        assert!(found[0].summary.contains("no longer read"));
        assert!(found[0].detail.contains(&path.display().to_string()));
        assert!(found[0].detail.contains("config.toml"));
        let said = format!("{} {}", found[0].summary, found[0].detail);
        assert!(!said.contains("max_turns"), "the contents are not shown");

        std::fs::remove_file(&path).unwrap();
        assert!(check_harness_overrides(&root).is_empty(), "deleted");
        std::fs::remove_dir_all(&root).ok();
    }

    /// D1's two consequences, reported apart: the owner's file stops every
    /// run (broken, with the verb that fixes it); a learned one is skipped
    /// (attention: quiet by construction, so said here).
    #[test]
    fn a_rules_file_that_does_not_parse_is_reported_by_its_author() {
        let root = std::env::temp_dir()
            .join("mecha-doctor-test")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(root.join("rules")).unwrap();
        let broken = "[[rules]]\ntext = \"half\n";
        std::fs::write(root.join("rules/behavior.user.toml"), broken).unwrap();
        std::fs::write(root.join("rules/triage.learned.toml"), broken).unwrap();
        std::fs::write(
            root.join("rules/writing.learned.toml"),
            "[[rules]]\ntext = \"Fine.\"\n",
        )
        .unwrap();

        std::fs::write(root.join("rules/triage.user.toml"), broken).unwrap();
        std::fs::write(root.join("rules/behaviour.user.toml"), broken).unwrap();

        let found = check_rule_files(&root);
        assert_eq!(found.len(), 4, "{found:#?}");
        let user = found
            .iter()
            .find(|f| f.summary.contains("your `behavior`"))
            .unwrap();
        assert!(matches!(user.severity, Severity::Broken));
        assert!(user.summary.contains("every run refuses to start"));
        // Only the classifier reads triage: no claim about every run.
        let triage = found
            .iter()
            .find(|f| f.summary.contains("your `triage`"))
            .unwrap();
        assert!(
            triage.summary.contains("mail classify"),
            "{}",
            triage.summary
        );
        // A typo'd domain is read by nothing, so nothing stops over it.
        let typo = found
            .iter()
            .find(|f| f.summary.contains("behaviour"))
            .unwrap();
        assert!(matches!(typo.severity, Severity::Attention));
        assert!(
            typo.summary.contains("no run or pass reads"),
            "{}",
            typo.summary
        );
        let argv = &user.remedy.as_ref().unwrap().argv;
        assert_eq!(argv[..4], ["mecha", "rules", "edit", "--user"]);
        let learned = found
            .iter()
            .find(|f| f.summary.contains("learned `triage`"))
            .unwrap();
        assert!(matches!(learned.severity, Severity::Attention));
        std::fs::remove_dir_all(&root).ok();
    }

    /// A booking that never reached the calendar for a reason the sweep did
    /// **not** record. Every failure other than a collision writes no ledger
    /// line at all — a bail before `append`, an errored create, a sweep that
    /// is not running, or a machine with no mail configured — so the record is
    /// in neither `created` nor `conflicted`, never settles, and sits in
    /// `drained`, which is outside `WAITING_ON_OWNER` and therefore outside
    /// every other finding here.
    #[test]
    fn a_booking_stuck_unswept_is_named_once_it_is_older_than_patience() {
        let dir = std::env::temp_dir().join(format!(
            "doctor-unswept-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |seq: i64, body: serde_json::Value| {
            std::fs::write(
                dir.join(format!("{seq:010}-book.json")),
                serde_json::to_string(&body).unwrap(),
            )
            .unwrap()
        };
        let booking = |seq: i64, state: &str, drained: &str| {
            serde_json::json!({
                "seq": seq, "type_id": "book", "state": state,
                "created_at": drained, "drained_at": drained, "valid": true,
                "values": {
                    "_booking_id": format!("b{seq}"),
                    "_slot_start": "2026-09-30T14:00:00Z",
                    "_slot_end": "2026-09-30T15:00:00Z",
                },
            })
        };

        write(1, booking(1, "drained", "2026-09-10T00:00:00Z")); // long overdue
        write(2, booking(2, "drained", "2026-09-16T00:00:00Z")); // just arrived
        write(3, booking(3, "booked", "2026-09-10T00:00:00Z")); // settled fine

        let found = check_frontdoor(&dir, utc("2026-09-16T01:00:00Z"), None);
        let stuck: Vec<_> = found
            .iter()
            .filter(|f| f.summary.contains("has not reached your calendar"))
            .collect();
        assert_eq!(stuck.len(), 1, "only the overdue unswept one");
        assert!(stuck[0].summary.contains("booking 1"));
        assert_eq!(stuck[0].severity, Severity::Broken);
        assert!(
            stuck[0].detail.contains("mecha-mail bookings"),
            "the remedy has to name what is not running"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    const NOW: &str = "2026-08-14T12:00:00Z";

    /// A scratch mecha home, unique per test and thread.
    fn home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mecha-doctor-test-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_marker(home: &Path, account: &str, body: &str) {
        let dir = home.join("mail").join(account);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("auth_error.json"), body).unwrap();
    }

    /// The mail crate's stores are wherever it keeps them, not under the
    /// mecha home: a dead login in a registry that lives elsewhere (as with
    /// `$MECHA_MAIL_DIR` set) is found, and a stray `mail/` under the home is
    /// not mistaken for it. On the old `home.join("mail")` the first half
    /// reported all clear over a revoked token.
    #[test]
    fn the_mail_stores_are_read_where_the_mail_crate_keeps_them() {
        let mecha_home = home("stores-home");
        let elsewhere = home("stores-elsewhere");
        write_marker(&elsewhere, "personal", &valid_marker());
        std::fs::create_dir_all(elsewhere.join("google")).unwrap();
        std::fs::write(
            elsewhere.join("google").join("auth_error.json"),
            valid_marker(),
        )
        .unwrap();
        let stores = MailStores {
            registry: Some(elsewhere.join("mail")),
            legacy: vec![("google", Some(elsewhere.join("google")))],
        };
        let found = examine_with(&mecha_home, &stores, utc(NOW));
        let mail: Vec<_> = found.iter().filter(|f| f.component == "mail").collect();
        assert!(
            mail.iter()
                .filter(|f| f.severity == Severity::Broken)
                .count()
                >= 2,
            "both the registry and the legacy marker are found: {mail:?}"
        );
        // And a dead login under the mecha home's own `mail/` is not the
        // registry's: the old `home.join("mail")` reported exactly this one.
        let stray = home("stores-stray");
        write_marker(&stray, "personal", &valid_marker());
        let empty = home("stores-empty");
        let at_home = examine_with(
            &stray,
            &MailStores {
                registry: Some(empty.clone()),
                legacy: Vec::new(),
            },
            utc(NOW),
        );
        assert!(
            !at_home
                .iter()
                .any(|f| f.component == "mail" && f.severity == Severity::Broken),
            "a marker under the home is not read as the registry's: {at_home:?}"
        );
        std::fs::remove_dir_all(&stray).ok();
        std::fs::remove_dir_all(&empty).ok();
        std::fs::remove_dir_all(&mecha_home).ok();
        std::fs::remove_dir_all(&elsewhere).ok();
    }

    /// The location rule itself, which the injected-value test above cannot
    /// see: the legacy stores resolve by the mail crate's
    /// `token::provider_path` — the variable, else `~/.mecha/<provider>`
    /// under the real home, never the mecha home — and `of_owner` asks the
    /// variables the mail crate sets. On the old code `of_owner` did not
    /// exist and the answer was `home.join(provider)` (found on review of
    /// #432).
    #[test]
    fn the_legacy_stores_follow_the_mail_crates_rule() {
        use crate::onboarding::legacy_store_dir;
        // The crate's one environment lock: the blocks below move the real
        // mail-store variables, which `feature::Facts::read` reads from other
        // threads — a `setenv` racing a `getenv` is a data race on `environ`,
        // not just a window (review of #432).
        let _lock = crate::work::tests::lock();
        // A variable nothing else reads, so no parallel test races it. An
        // empty value is a configured empty path, not the fallback — that is
        // `token::provider_path`'s rule, mirrored as it is, though
        // `work::mecha_home` treats an empty `$MECHA_HOME` as unset.
        let var = "MECHA_TEST_LEGACY_STORE_DIR_432";
        std::env::remove_var(var);
        let fallback = legacy_store_dir("google", var).unwrap();
        std::env::set_var(var, "/tmp/somewhere-else");
        let set = legacy_store_dir("google", var).unwrap();
        std::env::remove_var(var);
        assert_eq!(
            fallback,
            dirs::home_dir().unwrap().join(".mecha").join("google"),
            "the fallback is the real home's, whatever $MECHA_HOME says"
        );
        assert_eq!(set, PathBuf::from("/tmp/somewhere-else"));

        // `of_owner` names the mail crate's variables. Held under the lock
        // above; each block also restores before it asserts, so a failure
        // cannot leak the variable into the tests after it.
        let restore = std::env::var("MECHA_GOOGLE_DIR").ok();
        std::env::set_var("MECHA_GOOGLE_DIR", "/tmp/google-elsewhere");
        let legacy = MailStores::of_owner().legacy;
        match restore {
            Some(v) => std::env::set_var("MECHA_GOOGLE_DIR", v),
            None => std::env::remove_var("MECHA_GOOGLE_DIR"),
        }
        assert!(
            legacy.contains(&("google", Some(PathBuf::from("/tmp/google-elsewhere")))),
            "{legacy:?}"
        );

        // And the public `examine` locates the stores through `of_owner`
        // rather than taking the home's — the wiring the test module's
        // `examine` shadow cannot see. Every mail variable points at a temp
        // dir, so no real store is read.
        let vars = ["MECHA_MAIL_DIR", "MECHA_GOOGLE_DIR", "MECHA_OUTLOOK_DIR"];
        let saved: Vec<_> = vars.iter().map(|v| std::env::var(v).ok()).collect();
        let registry = home("owner-registry");
        let empty_home = home("owner-home");
        write_marker(&registry, "personal", &valid_marker());
        std::env::set_var("MECHA_MAIL_DIR", registry.join("mail"));
        std::env::set_var("MECHA_GOOGLE_DIR", registry.join("google"));
        std::env::set_var("MECHA_OUTLOOK_DIR", registry.join("outlook"));
        let located = MailStores::of_owner().registry;
        let found = super::examine(&empty_home, utc(NOW));
        for (v, old) in vars.iter().zip(saved) {
            match old {
                Some(val) => std::env::set_var(v, val),
                None => std::env::remove_var(v),
            }
        }
        assert_eq!(located, Some(registry.join("mail")));
        assert!(
            found
                .iter()
                .any(|f| f.component == "mail" && f.severity == Severity::Broken),
            "examine found the dead login in $MECHA_MAIL_DIR: {found:?}"
        );
        std::fs::remove_dir_all(&registry).ok();
        std::fs::remove_dir_all(&empty_home).ok();
    }

    /// A legacy store that cannot be located is said, not dropped.
    #[test]
    fn an_unlocatable_legacy_store_is_a_finding() {
        let found = check_legacy_mail(&[("outlook", None)]);
        assert_eq!(found.len(), 1);
        assert!(found[0].summary.contains("outlook") || found[0].detail.contains("outlook"));
    }

    fn valid_marker() -> String {
        json!({
            "at": "2026-08-11T09:00:00Z",
            "message": "the refresh token was revoked — run `mecha-mail auth personal --provider google` to sign in again",
        })
        .to_string()
    }

    fn pending_item(home: &Path, id: &str, created_at: &str, error: Option<&str>) {
        let item = OutboxItem {
            task_mail: None,
            mail_receipt: None,
            answering: None,
            predictions: Vec::new(),
            outcomes: Vec::new(),
            delivery_attempts: Vec::new(),
            output: None,
            author: Default::default(),
            filled_defaults: Vec::new(),
            call_id: None,
            id: id.to_string(),
            status: "pending".into(),
            tool: "mail__send".into(),
            kind: OutboxKind::Message,
            args_before: json!({"to": "a@x.org"}),
            args: json!({"to": "a@x.org"}),
            summary: "mail__send to a@x.org".into(),
            session_id: None,
            workspace: None,
            taint: Taint::default(),
            created_at: created_at.to_string(),
            resolved_at: None,
            reason: None,
            edited_by: None,
            resolved_by: None,
            error: error.map(String::from),
        };
        let dir = home.join("outbox");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{id}.json")),
            serde_json::to_string_pretty(&item).unwrap(),
        )
        .unwrap();
    }

    fn request(home: &Path, seq: i64, state: &str, drained_at: &str) {
        let dir = home.join("requests");
        std::fs::create_dir_all(&dir).unwrap();
        let record = json!({
            "seq": seq,
            "type_id": "meeting",
            "state": state,
            "created_at": drained_at,
            "drained_at": drained_at,
            "valid": true,
            "values": {},
            "free_text": [],
        });
        std::fs::write(
            dir.join(format!("{seq:010}-meeting.json")),
            record.to_string(),
        )
        .unwrap();
    }

    fn trigger_file(home: &Path, name: &str, extra: &str) {
        let dir = home.join("triggers");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{name}.toml")),
            format!(
                "schedule = \"0 7 * * *\"\nprompt = \"brief me\"\ntimezone = \"UTC\"\n\
                 created_at = \"2026-08-01T00:00:00Z\"\n{extra}"
            ),
        )
        .unwrap();
    }

    fn ledger_row(home: &Path, row: &serde_json::Value) {
        use std::io::Write;
        let dir = home.join("triggers");
        std::fs::create_dir_all(&dir).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("runs.jsonl"))
            .unwrap();
        writeln!(file, "{row}").unwrap();
    }

    fn of<'a>(findings: &'a [Finding], component: &str) -> Vec<&'a Finding> {
        findings
            .iter()
            .filter(|f| f.component == component)
            .collect()
    }

    #[test]
    fn a_dead_auth_marker_is_found_and_an_absent_one_is_not() {
        let home = home("dead-auth");
        write_marker(&home, "personal", &valid_marker());
        // A healthy account: a directory with credentials and no marker.
        std::fs::create_dir_all(home.join("mail").join("campus")).unwrap();
        std::fs::write(
            home.join("mail").join("accounts.toml"),
            "[[account]]\nname = \"personal\"\nprovider = \"google\"\n\
             [[account]]\nname = \"campus\"\nprovider = \"outlook\"\n",
        )
        .unwrap();

        let findings = examine(&home, utc(NOW));
        let mail = of(&findings, "mail");
        assert_eq!(mail.len(), 1, "{findings:#?}");
        assert_eq!(mail[0].severity, Severity::Broken);
        assert!(mail[0].summary.contains("personal"), "{}", mail[0].summary);
        let remedy = mail[0].remedy.as_ref().expect("a dead login has a way out");
        assert_eq!(
            remedy.argv,
            vec!["mecha-mail", "auth", "personal", "--provider", "google"]
        );
        assert!(
            remedy.needs_terminal,
            "an OAuth flow needs the real terminal"
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_provider_the_registry_cannot_name_is_omitted_from_the_remedy_not_guessed() {
        let home = home("no-registry");
        // No accounts.toml at all.
        write_marker(&home, "personal", &valid_marker());

        let findings = examine(&home, utc(NOW));
        let mail = of(&findings, "mail");
        assert_eq!(mail.len(), 1);
        let remedy = mail[0].remedy.as_ref().unwrap();
        assert_eq!(remedy.argv, vec!["mecha-mail", "auth", "personal"]);
        // The marker's message names the full command, and it rides in the
        // detail so the operator still sees the provider.
        assert!(
            mail[0].detail.contains("--provider google"),
            "{}",
            mail[0].detail
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    /// Legacy per-provider stores (`<home>/google/oauth.json`, still served
    /// by the shipped `mecha-google` binary) get the same marker beside
    /// their credentials — and the old scan, which read only
    /// `<home>/mail/*/`, walked straight past it.
    #[test]
    fn a_marker_in_a_legacy_per_provider_store_is_found_and_proposes_import() {
        let home = home("legacy-auth");
        let dir = home.join("google");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("auth_error.json"),
            json!({
                "at": "2026-08-11T09:00:00Z",
                "message": "account `google`: refresh token expired or revoked — run `mecha-mail auth google --provider google` (invalid_grant)",
            })
            .to_string(),
        )
        .unwrap();

        let findings = examine(&home, utc(NOW));
        let mail = of(&findings, "mail");
        assert_eq!(mail.len(), 1, "{findings:#?}");
        assert_eq!(mail[0].severity, Severity::Broken);
        assert!(
            mail[0].summary.contains("legacy google"),
            "{}",
            mail[0].summary
        );
        // The marker's message names the exact re-auth command; it must ride
        // in the detail.
        assert!(
            mail[0]
                .detail
                .contains("run `mecha-mail auth google --provider google`"),
            "{}",
            mail[0].detail
        );
        let remedy = mail[0].remedy.as_ref().expect("a way out");
        assert_eq!(
            remedy.argv,
            vec!["mecha-mail", "import", "google", "--provider", "google"]
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_unparseable_marker_is_a_store_unreadable_finding_not_a_crash() {
        let home = home("bad-marker");
        write_marker(&home, "personal", "{ this is not json");

        let findings = examine(&home, utc(NOW));
        let mail = of(&findings, "mail");
        assert_eq!(mail.len(), 1, "{findings:#?}");
        assert!(
            mail[0].summary.starts_with("store unreadable:"),
            "{}",
            mail[0].summary
        );
        assert!(mail[0].summary.contains("personal"), "{}", mail[0].summary);

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_pending_item_with_an_error_is_broken_and_a_resolved_one_is_not() {
        let home = home("outbox-error");
        pending_item(
            &home,
            "20260814-000001-aaa",
            NOW,
            Some("server unreachable"),
        );
        // A sent item with an old date and even an error field: never flagged.
        let mut sent = json!({
            "id": "20260810-000001-bbb",
            "status": "sent",
            "tool": "mail__send",
            "args_before": {},
            "args": {},
            "summary": "mail__send",
            "created_at": "2026-08-01T00:00:00Z",
        });
        sent["error"] = json!(null);
        std::fs::write(
            home.join("outbox").join("20260810-000001-bbb.json"),
            sent.to_string(),
        )
        .unwrap();

        let findings = examine(&home, utc(NOW));
        let outbox = of(&findings, "outbox");
        assert_eq!(outbox.len(), 1, "{findings:#?}");
        assert_eq!(outbox[0].severity, Severity::Broken);
        assert!(
            outbox[0]
                .summary
                .contains("release failed: server unreachable"),
            "{}",
            outbox[0].summary
        );
        let remedy = outbox[0].remedy.as_ref().unwrap();
        assert_eq!(remedy.argv, vec!["mecha", "outbox", "review"]);

        let _ = std::fs::remove_dir_all(&home);
    }

    fn question(home: &Path, id: &str, asked_at: &str, status: &str) {
        let dir = home.join("questions");
        std::fs::create_dir_all(&dir).unwrap();
        let q = crate::questions::Question {
            id: id.into(),
            status: status.into(),
            kind: Default::default(),
            plan: None,
            question: "Which address should the letter go to?".into(),
            options: vec![],
            session_id: "sess-1".into(),
            task_id: Some("task-9".into()),
            workspace: None,
            taint: Default::default(),
            asked_at: asked_at.into(),
            dismissed_at: None,
            answered_at: None,
            answer: None,
            goal: None,
            resume: Default::default(),
            trigger: None,
        };
        std::fs::write(
            dir.join(format!("{id}.json")),
            serde_json::to_string_pretty(&q).unwrap(),
        )
        .unwrap();
    }

    /// Shorter patience than a stale draft's 48h, because the cost differs: a
    /// pending draft is finished work sitting safely, while an unanswered
    /// question is a run that stopped and a task parked in `waiting`.
    #[test]
    fn an_unanswered_question_is_stale_at_25_hours_and_not_at_23() {
        let home = home("questions-stale");
        question(
            &home,
            "20260813-100000-aaaaaaaa",
            "2026-08-13T10:00:00Z",
            "open",
        );
        let findings = examine(&home, utc(NOW));
        let qs = of(&findings, "questions");
        assert_eq!(qs.len(), 1, "{findings:#?}");
        assert_eq!(qs[0].severity, Severity::Attention);
        assert!(
            qs[0].summary.contains("cannot continue"),
            "{:?}",
            qs[0].summary
        );
        assert_eq!(
            qs[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "questions", "list"],
            "doctor lists what is stuck; it never answers for the owner"
        );

        let fresh = home;
        let _ = std::fs::remove_dir_all(fresh.join("questions"));
        question(
            &fresh,
            "20260813-130000-bbbbbbbb",
            "2026-08-13T13:00:00Z",
            "open",
        );
        assert!(of(&examine(&fresh, utc(NOW)), "questions").is_empty());
        let _ = std::fs::remove_dir_all(&fresh);
    }

    /// An answered question is history, however old. Ageing the record rather
    /// than the *waiting* would turn the permanent archive into a permanent
    /// finding — the store never deletes, so this would only ever grow.
    #[test]
    fn an_answered_question_never_ages_into_a_finding() {
        let home = home("questions-answered");
        question(
            &home,
            "20260701-100000-cccccccc",
            "2026-07-01T10:00:00Z",
            "answered",
        );
        question(
            &home,
            "20260701-100000-dddddddd",
            "2026-07-01T10:00:00Z",
            "abandoned",
        );
        assert!(of(&examine(&home, utc(NOW)), "questions").is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Never having asked is not a problem and must not read as one — a
    /// machine that has delegated no tasks has no question store at all.
    #[test]
    fn a_store_that_was_never_created_is_not_a_finding() {
        let home = home("questions-absent");
        assert!(of(&examine(&home, utc(NOW)), "questions").is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_pending_draft_is_stale_at_49_hours_and_not_at_47() {
        let home = home("outbox-stale");
        // 49h before NOW.
        pending_item(&home, "20260812-110000-old", "2026-08-12T11:00:00Z", None);
        let findings = examine(&home, utc(NOW));
        let outbox = of(&findings, "outbox");
        assert_eq!(outbox.len(), 1, "{findings:#?}");
        assert_eq!(outbox[0].severity, Severity::Attention);
        assert!(outbox[0].summary.contains("pending for more than 48h"));
        assert_eq!(
            outbox[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "outbox", "review"],
            "the remedy is the review surface, never send"
        );

        // 47h old: a person may simply not have reviewed yet.
        let fresh = home;
        let _ = std::fs::remove_dir_all(fresh.join("outbox"));
        pending_item(&fresh, "20260812-130000-new", "2026-08-12T13:00:00Z", None);
        let findings = examine(&fresh, utc(NOW));
        assert!(of(&findings, "outbox").is_empty(), "{findings:#?}");

        let _ = std::fs::remove_dir_all(&fresh);
    }

    fn reflection_line(id: &str, origin: &str, processed: bool, created_at: &str) -> String {
        reflection_line_with_intervention(id, origin, processed, created_at, "")
    }

    /// Same record, with the `intervention` text a caller wants to control —
    /// for a reflection stored `clean` before `is_harness_voice` existed,
    /// whose *effective* provenance (`Reflexion::provenance`) is `Derived`
    /// once the text is mecha's own.
    fn reflection_line_with_intervention(
        id: &str,
        origin: &str,
        processed: bool,
        created_at: &str,
        intervention: &str,
    ) -> String {
        serde_json::json!({
            "id": id,
            "domain": "behavior",
            "session_id": "s",
            "trigger": "steer",
            "context": "",
            "intervention": intervention,
            "reflexion_text": "test",
            "is_processed": processed,
            "created_at": created_at,
            "origin": origin,
            // Placed on the agent (D3, row 2e-3): the class `learn` mines.
            "attribution": {"class": "behaviour", "basis": "no_fact"},
        })
        .to_string()
    }

    /// A reflection the owner refused with `/learning`'s `d` key — the
    /// counterpart provenance exclusion is blind to: `learnable()` checks
    /// the drop before it checks origin, so a naive `!learnable()` count
    /// cannot tell "the gate excluded this" from "the owner refused this".
    fn reflection_line_dropped(id: &str, origin: &str, created_at: &str) -> String {
        serde_json::json!({
            "id": id,
            "domain": "behavior",
            "session_id": "s",
            "trigger": "steer",
            "context": "",
            "intervention": "",
            "reflexion_text": "test",
            "is_processed": false,
            "created_at": created_at,
            "origin": origin,
            "dropped_at": created_at,
        })
        .to_string()
    }

    fn write_reflections(home: &Path, lines: &[String]) {
        let dir = home.join("learning");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("reflections.jsonl"), lines.join("\n")).unwrap();
    }

    /// **A loop that just consolidated is not starved**, and this is the
    /// case that reports starvation loudest without the guard: `learn` marks
    /// its reflections processed, so the clean pool it leaves is empty by
    /// construction and every remaining exclusion becomes the whole picture.
    ///
    /// Latent while learning staged proposals and consumed nothing; live
    /// consolidation made it the normal state on 2026-08-29, when `doctor`
    /// called the learner starved minutes after it turned 28 reflections
    /// into 12 rules.

    #[test]
    fn a_learner_that_just_ran_is_not_starved() {
        let home = home("learning-just-ran");
        let root = home.join("learning");
        std::fs::create_dir_all(&root).unwrap();

        // Twelve exclusions and an empty clean pool: the starved shape.
        let mut lines = String::new();
        for i in 0..12 {
            lines.push_str(&format!(
                r#"{{"id":"x{i}","domain":"behavior","session_id":"s","trigger":"steer","context":"c","intervention":"i","reflexion_text":"t","error_type":null,"confidence":null,"is_processed":false,"leap_run_id":null,"created_at":"2026-08-28T00:00:00Z","origin":"untrusted","evidence":"full"}}
"#
            ));
        }
        std::fs::write(root.join("reflections.jsonl"), &lines).unwrap();

        let now = DateTime::parse_from_rfc3339("2026-08-29T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // With no pass on record, that is genuine starvation.
        assert!(
            check_learning(&root, &root.join("no-sessions"), now)
                .iter()
                .any(|f| f.summary.contains("starved")),
            "an unfed learner with no recent pass is starved"
        );

        // A pass hours ago explains the empty pool, and the finding goes.
        std::fs::write(
            root.join("runs.jsonl"),
            "{\"id\":\"r1\",\"domain\":\"behavior\",\"reflexions_processed\":28,\"rules_before\":0,\"rules_after\":12,\"created_at\":\"2026-08-29T09:00:00Z\"}\n",
        )
        .unwrap();
        assert!(
            check_learning(&root, &root.join("no-sessions"), now).is_empty(),
            "a consolidation nine hours ago is the pool being consumed, not starvation"
        );

        // A pass from last month does not explain today's empty pool.
        std::fs::write(
            root.join("runs.jsonl"),
            "{\"id\":\"r1\",\"domain\":\"behavior\",\"reflexions_processed\":28,\"rules_before\":0,\"rules_after\":12,\"created_at\":\"2026-07-20T09:00:00Z\"}\n",
        )
        .unwrap();
        assert!(
            check_learning(&root, &root.join("no-sessions"), now)
                .iter()
                .any(|f| f.summary.contains("starved")),
            "a pass five weeks old explains nothing about today"
        );

        // A *retirement* pass hours ago consumed nothing — `rules
        // propose-retirements --apply` appends a LeapRun with
        // `reflexions_processed: 0`, nightly — so it must not read as the
        // pool having been consumed.
        std::fs::write(
            root.join("runs.jsonl"),
            "{\"id\":\"r2\",\"domain\":\"behavior\",\"reflexions_processed\":0,\"rules_before\":12,\"rules_after\":11,\"created_at\":\"2026-08-29T09:00:00Z\"}\n",
        )
        .unwrap();
        assert!(
            check_learning(&root, &root.join("no-sessions"), now)
                .iter()
                .any(|f| f.summary.contains("starved")),
            "a retirement pass consumed no reflections and must not silence starvation"
        );

        std::fs::remove_dir_all(&home).ok();
    }

    /// A legacy `.git` is the owner's standing decision, not distress: it is
    /// named by a note, never a finding (which would keep doctor red on every
    /// install from before the cutover) and never a runnable remedy.
    #[test]
    fn a_legacy_learning_git_directory_is_a_note_not_a_finding() {
        let home = home("learning-legacy-git");
        let root = home.join("learning");
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(legacy_learning_git(&root), None);

        std::fs::create_dir_all(root.join(".git")).unwrap();
        assert_eq!(legacy_learning_git(&root), Some(root.join(".git")));
        assert!(
            check_learning(&root, &root.join("no-sessions"), Utc::now()).is_empty(),
            "a standing decision must not make doctor exit non-zero"
        );
    }

    /// A clean pool at the floor that `learn` will never consolidate — every
    /// reflection a data error, a gap or unattributed (D3, row 2e-3) — is not
    /// a pool at all, and must not silence starvation: those records sit
    /// unprocessed for good. Fails with `learnable()` alone deciding
    /// "waiting", which is what it was.
    #[test]
    fn reflections_learn_will_not_mine_do_not_silence_starvation() {
        let home = home("learning-starved-unattributed");
        let mut lines: Vec<String> = (0..12)
            .map(|i| reflection_line(&format!("u{i}"), "untrusted", false, "2026-08-13T12:00:00Z"))
            .collect();
        for (i, attribution) in [
            serde_json::json!({"class": "data", "basis": "wrong_given"}),
            serde_json::json!({"class": "gap", "basis": "neither_given"}),
            serde_json::Value::Null,
        ]
        .into_iter()
        .enumerate()
        {
            let mut v: serde_json::Value = serde_json::from_str(&reflection_line(
                &format!("c{i}"),
                "clean",
                false,
                "2026-08-05T00:00:00Z",
            ))
            .unwrap();
            v["attribution"] = attribution;
            lines.push(v.to_string());
        }
        write_reflections(&home, &lines);
        let findings = examine(&home, utc(NOW));
        let learning = of(&findings, "learning");
        assert_eq!(learning.len(), 1, "{findings:#?}");
        assert!(
            learning[0].summary.contains("12 of 15")
                && learning[0].summary.contains("3 withheld on attribution"),
            "withheld on attribution is not excluded by origin: {}",
            learning[0].summary
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A marked probe's clean reflections at the learn floor are withdrawn
    /// by `learn` and never consumed, so they must not read as a pool that
    /// silences starvation (review of #382). Fails with the mark unread,
    /// which is what it was.
    #[test]
    fn a_marked_sessions_reflections_do_not_silence_starvation() {
        let home = home("learning-starved-marked");
        let mut lines: Vec<String> = (0..12)
            .map(|i| reflection_line(&format!("u{i}"), "untrusted", false, "2026-08-13T12:00:00Z"))
            .collect();
        for i in 0..crate::learning::LEARN_MIN_REFLECTIONS {
            let mut v: serde_json::Value = serde_json::from_str(&reflection_line(
                &format!("probe{i}"),
                "clean",
                false,
                "2026-08-13T12:00:00Z",
            ))
            .unwrap();
            v["session_id"] = "s-probe".into();
            v["attribution"] = serde_json::json!({"class": "behaviour", "basis": "no_fact"});
            lines.push(v.to_string());
        }
        write_reflections(&home, &lines);
        // Unmarked, the probe's reflections are a pool at the floor: quiet.
        assert!(
            of(&examine(&home, utc(NOW)), "learning").is_empty(),
            "the fixture's pool must reach the floor, or the case below is vacuous"
        );
        crate::session::Marks::append(
            &home.join("sessions"),
            &crate::session::Mark {
                session_id: "s-probe".into(),
                action: crate::session::MarkAction::Experiment,
                at: Utc::now(),
                reason: None,
            },
        )
        .unwrap();
        let findings = examine(&home, utc(NOW));
        let learning = of(&findings, "learning");
        assert_eq!(learning.len(), 1, "{findings:#?}");
        assert!(
            learning[0].summary.contains("12 of 12")
                && learning[0]
                    .summary
                    .contains("3 more withdrawn by your experiment marks"),
            "{}",
            learning[0].summary
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The hole the case above cannot see (found on review): with nothing
    /// excluded by origin, a clean pool withheld whole on attribution must
    /// still raise the finding — the floor counts either gate — and the
    /// remedy follows it to `mecha reflections`, since the dry run shows
    /// origin and nothing about attribution. Fails with the floor on the
    /// origin count alone.
    #[test]
    fn a_pool_withheld_whole_on_attribution_is_starved_with_nothing_excluded_by_origin() {
        let home = home("learning-starved-attribution-only");
        let lines: Vec<String> = (0..10)
            .map(|i| {
                let mut v: serde_json::Value = serde_json::from_str(&reflection_line(
                    &format!("c{i}"),
                    "clean",
                    false,
                    "2026-08-13T12:00:00Z",
                ))
                .unwrap();
                v["attribution"] = serde_json::Value::Null;
                v.to_string()
            })
            .collect();
        write_reflections(&home, &lines);
        let findings = examine(&home, utc(NOW));
        let learning = of(&findings, "learning");
        assert_eq!(learning.len(), 1, "{findings:#?}");
        assert!(
            learning[0].summary.contains("0 of 10")
                && learning[0].summary.contains("10 withheld on attribution"),
            "{}",
            learning[0].summary
        );
        assert!(learning[0].detail.contains("`mecha reflections`"));
        assert!(
            !learning[0]
                .detail
                .contains("provenance gate keeps excluding")
                && !learning[0].detail.contains("excluded record"),
            "nothing was excluded by origin, and the detail must not say so: {}",
            learning[0].detail
        );
        assert_eq!(
            learning[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "reflections"]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_learner_fed_only_excluded_evidence_is_starved_and_a_met_floor_is_not() {
        let home = home("learning-starved");
        // 12 recent exclusions, one clean reflection stuck below the floor.
        let mut lines: Vec<String> = (0..12)
            .map(|i| reflection_line(&format!("u{i}"), "untrusted", false, "2026-08-13T12:00:00Z"))
            .collect();
        lines.push(reflection_line(
            "c1",
            "clean",
            false,
            "2026-08-05T00:00:00Z",
        ));
        write_reflections(&home, &lines);

        let findings = examine(&home, utc(NOW));
        let learning = of(&findings, "learning");
        assert_eq!(learning.len(), 1, "{findings:#?}");
        assert_eq!(learning[0].severity, Severity::Attention);
        assert!(
            learning[0].summary.contains("starved"),
            "{}",
            learning[0].summary
        );
        assert!(
            learning[0].summary.contains("12 of 13"),
            "{}",
            learning[0].summary
        );
        assert_eq!(
            learning[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "reflect", "--dry-run"],
            "the remedy shows classifications; nothing may loosen the gate"
        );

        // A domain at the floor means learn runs tonight: not starved.
        lines.push(reflection_line(
            "c2",
            "clean",
            false,
            "2026-08-06T00:00:00Z",
        ));
        lines.push(reflection_line(
            "c3",
            "clean",
            false,
            "2026-08-07T00:00:00Z",
        ));
        write_reflections(&home, &lines);
        let findings = examine(&home, utc(NOW));
        assert!(of(&findings, "learning").is_empty(), "{findings:#?}");

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn doctor_and_learn_count_the_same_mail_pool() {
        use crate::learning::{batches_by_region, Reflexion, LEARN_MIN_REFLECTIONS};
        let home = home("learning-family");
        let mut lines: Vec<_> = (0..12)
            .map(|i| reflection_line(&format!("u{i}"), "untrusted", false, NOW))
            .collect();
        let mut clean = Vec::new();
        for tool in [
            "mail__mail_reply",
            "mail__mail_search",
            "mail__mail_get_thread",
        ] {
            let mut r: Reflexion =
                serde_json::from_str(&reflection_line(tool, "clean", false, NOW)).unwrap();
            r.situation = Some(crate::situation::Situation::recorded(
                &[tool.into()],
                "steer",
                None,
                None,
            ));
            lines.push(serde_json::to_string(&r).unwrap());
            clean.push(r);
            write_reflections(&home, &lines);

            let batches = batches_by_region(clean.clone(), LEARN_MIN_REFLECTIONS);
            assert_eq!(batches.len(), 1);
            let (region, members) = &batches[0];
            assert_eq!(members.len(), clean.len());
            let findings = examine(&home, utc(NOW));
            let learning = of(&findings, "learning");
            if members.len() < LEARN_MIN_REFLECTIONS {
                assert_eq!(learning.len(), 1);
                let count = format!(
                    "[{}] {}/{}",
                    region.describe(),
                    members.len(),
                    LEARN_MIN_REFLECTIONS
                );
                assert!(learning[0].detail.contains(&count), "{learning:?}");
            } else {
                assert!(learning.is_empty(), "{learning:?}");
            }
        }
        let _ = std::fs::remove_dir_all(home);
    }

    /// The floor is per situation batch, as `learn` applies it: three
    /// clean reflections on three unrelated focus tools do not meet it,
    /// and the finding names each batch. Fails on the per-domain count.
    #[test]
    fn a_pool_split_across_situations_below_the_floor_is_still_starved() {
        let home = home("learning-starved-regions");
        let mut lines: Vec<String> = (0..12)
            .map(|i| reflection_line(&format!("u{i}"), "untrusted", false, "2026-08-13T12:00:00Z"))
            .collect();
        for (i, tool) in ["shell", "fs_write", "http_fetch"].iter().enumerate() {
            let mut v: serde_json::Value = serde_json::from_str(&reflection_line(
                &format!("c{i}"),
                "clean",
                false,
                "2026-08-05T00:00:00Z",
            ))
            .unwrap();
            v["trigger"] = serde_json::json!("denial");
            v["situation"] = serde_json::json!({ "tools": [tool], "trigger": "denial" });
            lines.push(v.to_string());
        }
        write_reflections(&home, &lines);
        let findings = examine(&home, utc(NOW));
        let learning = of(&findings, "learning");
        assert_eq!(learning.len(), 1, "{findings:#?}");
        assert!(learning[0].summary.contains("no situation batch reaches"));
        assert!(
            learning[0].detail.contains("[shell] 1/3"),
            "{}",
            learning[0].detail
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Dropping ten lessons is `/learning`'s intended use, and must not read
    /// as the provenance gate failing: "refused by the owner" and "held back
    /// by the gate" are opposite findings with opposite remedies, and
    /// conflating them would report a person's own decisions back to them as
    /// a starved learner.
    #[test]
    fn an_owners_drop_is_not_a_provenance_exclusion() {
        let home = home("learning-dropped");
        // Twelve reflections the owner refused by hand — enough to trip the
        // old, unsplit count, and recent enough to read as alive if it did.
        let lines: Vec<String> = (0..12)
            .map(|i| reflection_line_dropped(&format!("d{i}"), "untrusted", "2026-08-13T12:00:00Z"))
            .collect();
        write_reflections(&home, &lines);
        assert!(
            of(&examine(&home, utc(NOW)), "learning").is_empty(),
            "a dozen owner refusals must not read as a starved learner"
        );

        // Mixed with genuine provenance exclusions below the finding's own
        // floor: still quiet, because the drops must not pad the count that
        // decides whether the gate — not the owner — is the story.
        let mut lines = lines;
        lines.extend((0..5).map(|i| {
            reflection_line(&format!("u{i}"), "untrusted", false, "2026-08-13T12:00:00Z")
        }));
        write_reflections(&home, &lines);
        assert!(
            of(&examine(&home, utc(NOW)), "learning").is_empty(),
            "5 genuine exclusions is below the floor even with 12 drops beside them"
        );

        // Past the floor on genuine exclusions alone, the finding fires and
        // its own count excludes every drop.
        lines.extend((5..10).map(|i| {
            reflection_line(&format!("u{i}"), "untrusted", false, "2026-08-13T12:00:00Z")
        }));
        write_reflections(&home, &lines);
        let findings = examine(&home, utc(NOW));
        let learning = of(&findings, "learning");
        assert_eq!(learning.len(), 1, "{findings:#?}");
        assert!(
            learning[0].summary.contains("10 of"),
            "the 12 drops must not be counted as excluded: {}",
            learning[0].summary
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    /// Two reflections stored `clean` before `is_harness_voice` existed —
    /// mecha's own nudge, mined as though a person had typed it — must not
    /// count toward the waiting pool just because the *stored* field says
    /// clean. `learn` skips them via `learnable()` and never marks them
    /// processed, so counting them here would let them sit in `waiting`
    /// forever and permanently suppress the very starvation they caused.
    #[test]
    fn a_reflection_stored_clean_before_harness_voice_existed_does_not_count_as_waiting() {
        let home = home("learning-harness-voice");
        let mut lines: Vec<String> = (0..10)
            .map(|i| reflection_line(&format!("u{i}"), "untrusted", false, "2026-08-13T12:00:00Z"))
            .collect();
        // Two self-authored nudges, recorded `clean` at the time.
        lines.push(reflection_line_with_intervention(
            "h1",
            "clean",
            false,
            "2026-08-05T00:00:00Z",
            crate::agent::FINAL_ANSWER_NUDGE,
        ));
        lines.push(reflection_line_with_intervention(
            "h2",
            "clean",
            false,
            "2026-08-06T00:00:00Z",
            crate::agent::FINAL_ANSWER_NUDGE,
        ));
        // One genuine clean reflection: the floor is 3, so under the old
        // origin-only count this domain would read 3/3 (not starved) —
        // under `learnable()` it reads 1/3, and the finding still fires.
        lines.push(reflection_line(
            "c1",
            "clean",
            false,
            "2026-08-07T00:00:00Z",
        ));
        write_reflections(&home, &lines);

        let findings = examine(&home, utc(NOW));
        let learning = of(&findings, "learning");
        assert_eq!(learning.len(), 1, "{findings:#?}");
        assert!(
            learning[0].summary.contains("starved"),
            "the two harness-voice records must not read as met-floor evidence: {}",
            learning[0].summary
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn thin_or_dormant_exclusion_is_not_starvation() {
        let home = home("learning-thin");
        // Nine exclusions: below the evidence floor, silence means nothing yet.
        let lines: Vec<String> = (0..9)
            .map(|i| reflection_line(&format!("u{i}"), "untrusted", false, "2026-08-13T12:00:00Z"))
            .collect();
        write_reflections(&home, &lines);
        assert!(of(&examine(&home, utc(NOW)), "learning").is_empty());

        // Twelve exclusions, all long stale: a dormant loop, not a starved one
        // — the newest excluded reflection is months before NOW.
        let lines: Vec<String> = (0..12)
            .map(|i| reflection_line(&format!("u{i}"), "untrusted", false, "2026-05-01T12:00:00Z"))
            .collect();
        write_reflections(&home, &lines);
        assert!(of(&examine(&home, utc(NOW)), "learning").is_empty());

        // Processed clean reflections do not count toward the waiting pool —
        // consumed evidence is not a pool the floor can be met from.
        let mut lines: Vec<String> = (0..12)
            .map(|i| reflection_line(&format!("u{i}"), "untrusted", false, "2026-08-13T12:00:00Z"))
            .collect();
        for i in 0..3 {
            lines.push(reflection_line(
                &format!("p{i}"),
                "clean",
                true,
                "2026-08-05T00:00:00Z",
            ));
        }
        write_reflections(&home, &lines);
        let findings = examine(&home, utc(NOW));
        assert_eq!(of(&findings, "learning").len(), 1, "{findings:#?}");

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_failed_extraction_is_broken_at_any_age() {
        let home = home("frontdoor-failed");
        request(&home, 12, crate::frontdoor::EXTRACTION_FAILED, NOW);

        let findings = examine(&home, utc(NOW));
        let front = of(&findings, "frontdoor");
        assert_eq!(front.len(), 1, "{findings:#?}");
        assert_eq!(front[0].severity, Severity::Broken);
        assert!(front[0].summary.contains("12"), "{}", front[0].summary);
        assert_eq!(
            front[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "frontdoor", "list"]
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_request_waiting_on_me_is_stale_at_73_hours_and_not_at_71() {
        let home = home("frontdoor-stale");
        // 73h before NOW.
        request(
            &home,
            1,
            crate::frontdoor::AWAITING_ME,
            "2026-08-11T11:00:00Z",
        );
        let findings = examine(&home, utc(NOW));
        let front = of(&findings, "frontdoor");
        assert_eq!(front.len(), 1, "{findings:#?}");
        assert_eq!(front[0].severity, Severity::Attention);
        assert!(front[0].summary.contains("waiting on you"));

        // 71h: not yet.
        let _ = std::fs::remove_dir_all(home.join("requests"));
        request(
            &home,
            2,
            crate::frontdoor::AWAITING_ME,
            "2026-08-11T13:00:00Z",
        );
        let findings = examine(&home, utc(NOW));
        assert!(of(&findings, "frontdoor").is_empty(), "{findings:#?}");

        // And a state waiting on the *requester* is never the user's fault.
        let _ = std::fs::remove_dir_all(home.join("requests"));
        request(
            &home,
            3,
            crate::frontdoor::NEEDS_INFO,
            "2026-08-01T00:00:00Z",
        );
        let findings = examine(&home, utc(NOW));
        assert!(of(&findings, "frontdoor").is_empty(), "{findings:#?}");

        let _ = std::fs::remove_dir_all(&home);
    }

    /// `triaged` means "triage considered it and drafted nothing — a person
    /// has to decide", and nothing ever re-triages it: left off the
    /// waiting-on-me list it waits forever, invisibly.
    #[test]
    fn a_triaged_request_nothing_will_revisit_goes_stale() {
        let home = home("frontdoor-triaged");
        // 73h before NOW.
        request(&home, 4, crate::frontdoor::TRIAGED, "2026-08-11T11:00:00Z");
        // Older still, but waiting on the *stranger*: never the user's fault.
        request(
            &home,
            5,
            crate::frontdoor::NEEDS_INFO,
            "2026-08-01T00:00:00Z",
        );

        let findings = examine(&home, utc(NOW));
        let front = of(&findings, "frontdoor");
        assert_eq!(front.len(), 1, "{findings:#?}");
        assert_eq!(front[0].severity, Severity::Attention);
        assert!(front[0].detail.contains("triaged"), "{}", front[0].detail);
        assert!(
            !front[0].detail.contains("needs_info"),
            "needs_info waits on the requester: {}",
            front[0].detail
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    /// A HUD loader whose last refresh was refused is broken, names the
    /// board and loader, and carries the refresh command — and a board with
    /// nothing wrong says nothing.
    #[test]
    fn a_hud_loader_whose_refresh_was_refused_is_broken() {
        use crate::hud::store::{Store, Which};
        use chrono::TimeZone;
        let home = home("hud-refused");
        let hud = home.join("hud");
        let db = home.join("lab.sqlite");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TABLE v (day TEXT, n INTEGER); INSERT INTO v VALUES ('2031-04-17', 1);",
            )
            .unwrap();
        std::fs::create_dir_all(&hud).unwrap();
        std::fs::write(
            hud.join("sources.toml"),
            format!(
                "[source.lab]\nkind = \"sqlite\"\npath = \"{}\"\ncontent = \"owner\"\n",
                db.display()
            ),
        )
        .unwrap();
        let draft = home.join("draft/lab");
        std::fs::create_dir_all(draft.join("loaders")).unwrap();
        std::fs::write(
            draft.join("hud.json"),
            r#"{"version":1,"title":"Lab","datasets":["v"],"panels":[{"type":"table","title":"V","dataset":"v","columns":["day","n"]}]}"#,
        )
        .unwrap();
        std::fs::write(
            draft.join("loaders/v.toml"),
            "source = \"lab\"\nschedule = \"0 * * * *\"\nmax_rows = 10\nquery = \"SELECT day, n FROM v\"\n[[column]]\nname = \"day\"\ntype = \"date\"\n[[column]]\nname = \"n\"\ntype = \"integer\"\n",
        )
        .unwrap();
        let t = |m| Utc.with_ymd_and_hms(2031, 4, 17, 9, m, 0).unwrap();
        let store = Store::at(&hud);
        store.install(&draft, None, t(0)).unwrap().unwrap();
        store.refresh("lab", t(1), Which::All).unwrap().unwrap();
        assert!(
            !examine(&home, t(2)).iter().any(|f| f.component == "hud"),
            "a healthy board says nothing"
        );

        rusqlite::Connection::open(&db)
            .unwrap()
            .execute("UPDATE v SET n = 'lots'", [])
            .unwrap();
        store.refresh("lab", t(3), Which::All).unwrap().unwrap();
        let found: Vec<Finding> = examine(&home, t(4))
            .into_iter()
            .filter(|f| f.component == "hud")
            .collect();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].severity, Severity::Broken);
        assert!(found[0].summary.contains("lab/v") && found[0].summary.contains("refused"));
        assert_eq!(
            found[0].remedy.as_ref().unwrap().argv,
            ["mecha", "hud", "refresh", "lab"]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(feature = "memory-prototype")]
    #[test]
    fn agent_memory_without_a_fresh_backup_is_reported() {
        use crate::memory_home;
        let home = home("memory-backups");
        let said = |now: &str| -> Vec<String> {
            check_memory_backups(&home, now.parse().unwrap())
                .into_iter()
                .map(|f| f.summary)
                .collect()
        };
        assert!(said(NOW).is_empty(), "no store, nothing to copy");
        for file in [
            memory_home::db(&home),
            memory_home::key_file(&home),
            memory_home::authority(&home).join("identity"),
        ] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        assert_eq!(said(NOW), ["agent memory has no backup"]);
        let made: DateTime<Utc> = NOW.parse().unwrap();
        let dir = memory_home::backups_dir(&home).join(memory_home::backup_name(made));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(said(NOW).len(), 1, "a folder with no list is not a backup");
        std::fs::write(dir.join(memory_home::BACKUP_LIST), "{}").unwrap();
        assert!(said(NOW).is_empty());
        let late = made + MEMORY_BACKUP_STALE_AFTER + chrono::Duration::minutes(1);
        assert!(said(&late.to_rfc3339())[0].contains("last backed up on"));
        let ahead = made - MEMORY_BACKUP_STALE_AFTER - chrono::Duration::minutes(1);
        assert_eq!(said(&ahead.to_rfc3339()).len(), 1, "a clock that was wrong");
        // A store the backup would refuse is not offered one, however fresh
        // the last copy.
        use std::os::unix::fs::PermissionsExt;
        let mode = |bits| std::fs::Permissions::from_mode(bits);
        let keys = memory_home::key_file(&home).parent().unwrap().to_path_buf();
        std::fs::set_permissions(&keys, mode(0o000)).unwrap();
        let unreadable = check_memory_backups(&home, made);
        std::fs::set_permissions(&keys, mode(0o700)).unwrap();
        std::fs::remove_file(memory_home::key_file(&home)).unwrap();
        let incomplete = check_memory_backups(&home, made);
        for (found, fix) in [
            (unreadable, memory_home::READABLE),
            (incomplete, memory_home::REPAIR),
        ] {
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].detail, fix);
            assert!(found[0].remedy.is_none());
        }
    }

    /// The sampler refuses a sample it cannot read, so a stopped one is
    /// silent everywhere but here; a fresh minute says nothing.
    #[test]
    fn a_system_sampler_that_stopped_writing_is_reported() {
        let home = home("system-sampler");
        let system = home.join("system");
        std::fs::create_dir_all(&system).unwrap();
        let db = system.join("series.sqlite");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE system_minute (at TEXT PRIMARY KEY);")
            .unwrap();
        let sampler = |now: &str| -> Vec<Finding> {
            examine(&home, utc(now))
                .into_iter()
                .filter(|f| f.component == "system" && f.summary.contains("sampler"))
                .collect()
        };
        assert_eq!(sampler(NOW).len(), 1, "a store with no minute yet");

        c.execute(
            "INSERT INTO system_minute (at) VALUES ('2026-08-14 11:55:00')",
            [],
        )
        .unwrap();
        assert!(sampler(NOW).is_empty(), "five minutes old is running");
        let stopped = sampler("2026-08-14T12:30:00Z");
        assert_eq!(stopped.len(), 1, "{stopped:?}");
        assert_eq!(
            stopped[0].remedy.as_ref().unwrap().argv,
            ["mecha", "system", "sample"]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_schedule_check_stays_in_the_doctor_after_its_bell_until_recovery() {
        use crate::trigger::{CheckPlan, RunRecord, ScheduleCheck, Trigger, TriggerStore};
        use crate::wait::{CheckReach, Failure, Reading};
        let dir = crate::testdir::TestDir::new("check-health");
        let store = TriggerStore::open(dir.join("triggers")).unwrap();
        let mut t = Trigger::new("basket", "@hourly".parse().unwrap(), "Count");
        t.check = Some(ScheduleCheck {
            address: None,
            watching: "the count".into(),
            program: "'outside script'".into(),
        });
        store.save(&t, false).unwrap();
        let _claim = store.try_claim(&t.name).unwrap().unwrap();
        let now = utc(NOW);
        let mut since = None;
        for n in 1..=5 {
            let slot = now + chrono::Duration::hours(n);
            let row = RunRecord::started(&t.name, Some(slot), false);
            let mut plan = CheckPlan::load(&store, &t, &row, chrono_tz::UTC)
                .unwrap()
                .unwrap();
            let sample = match n {
                5 => Ok((
                    Reading {
                        text: "private value".into(),
                        tools: vec![],
                        taint: Default::default(),
                    },
                    CheckReach::default(),
                )),
                4 => Err(Failure::CodeOff),
                _ => Err(Failure::LocalRead),
            };
            assert_eq!(plan.sample(&store, &t, sample).unwrap().is_some(), n == 3);
            store.append_run(&row).unwrap();
            let streak = store.check_failures(&t, chrono_tz::UTC).unwrap();
            if n == 5 {
                assert!(streak.is_none());
            } else {
                let at = streak.unwrap().since.unwrap();
                assert_eq!(*since.get_or_insert(at), at);
            }
            let findings = check_triggers(store.root(), now, None);
            if n == 3 || n == 4 {
                let class = if n == 3 { "local_read" } else { "code_off" };
                assert_eq!(findings.len(), 1);
                let f = &findings[0];
                assert!(f.summary.contains("basket") && f.summary.contains(class));
                assert!(f.detail.contains(&format!("{n} times in a row since")));
                assert!(!f.detail.contains("outside script"));
            } else {
                assert!(findings.is_empty());
            }
        }
    }

    #[test]
    fn a_trigger_whose_last_run_failed_is_flagged_with_the_manual_probe() {
        let home = home("trigger-failed");
        trigger_file(&home, "morning", "");
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-13T07:00:00Z",
                "started_at": "2026-08-13T07:00:01Z",
                "status": "ok",
                "summary": "fine",
            }),
        );
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-14T07:00:00Z",
                "started_at": "2026-08-14T07:00:01Z",
                "status": "error",
                "error": "provider unreachable",
            }),
        );

        let findings = examine(&home, utc(NOW));
        let triggers = of(&findings, "triggers");
        assert_eq!(triggers.len(), 1, "{findings:#?}");
        assert_eq!(triggers[0].severity, Severity::Attention);
        assert!(triggers[0].summary.contains("morning"));
        assert!(triggers[0].detail.contains("provider unreachable"));
        assert_eq!(
            triggers[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "trigger", "run", "morning"],
            "a manual run is the safe probe: it never advances the schedule"
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    /// A skip is a row, not a run: the overlap/staleness bookkeeping the
    /// scheduler appends after a failure must not read as a recovery. The
    /// old check keyed on the literal last ledger row and reported nothing.
    #[test]
    fn a_skip_row_after_a_failed_run_does_not_hide_the_failure() {
        let home = home("trigger-skip-hides-error");
        trigger_file(&home, "morning", "");
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-13T07:00:00Z",
                "started_at": "2026-08-13T07:00:01Z",
                "status": "error",
                "error": "provider unreachable",
            }),
        );
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-14T07:00:00Z",
                "started_at": "2026-08-14T07:00:01Z",
                "status": "skipped-stale",
            }),
        );

        let findings = examine(&home, utc(NOW));
        let triggers = of(&findings, "triggers");
        assert_eq!(triggers.len(), 1, "{findings:#?}");
        assert!(
            triggers[0].summary.contains("most recent run failed"),
            "{}",
            triggers[0].summary
        );
        assert!(triggers[0].detail.contains("provider unreachable"));

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_ok_run_followed_by_a_skip_is_healthy() {
        let home = home("trigger-ok-then-skip");
        trigger_file(&home, "morning", "");
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-13T07:00:00Z",
                "started_at": "2026-08-13T07:00:01Z",
                "status": "ok",
            }),
        );
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-14T07:00:00Z",
                "started_at": "2026-08-14T07:00:01Z",
                "status": "skipped-overlap",
            }),
        );

        let findings = examine(&home, utc(NOW));
        assert!(of(&findings, "triggers").is_empty(), "{findings:#?}");

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_trigger_quietly_failing_a_third_of_its_calls_is_reported() {
        // Every run says `ok` and every briefing arrived. The only place the
        // degradation exists is the call counts, which nothing read before.
        let home = home("trigger-tool-errors");
        trigger_file(&home, "morning", "");
        for day in 10..15 {
            ledger_row(
                &home,
                &json!({
                    "trigger": "morning",
                    "slot": format!("2026-08-{day}T07:00:00Z"),
                    "started_at": format!("2026-08-{day}T07:00:01Z"),
                    "status": "ok",
                    "summary": "briefed",
                    "tool_calls": 6,
                    "tool_errors": 3,
                }),
            );
        }

        let findings = examine(&home, utc(NOW));
        let triggers = of(&findings, "triggers");
        assert_eq!(triggers.len(), 1, "{findings:#?}");
        assert_eq!(triggers[0].severity, Severity::Attention);
        assert!(
            triggers[0].summary.contains("15 of 30"),
            "{}",
            triggers[0].summary
        );
        assert_eq!(
            triggers[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "trigger", "show", "morning"],
            "reading is the remedy — what to change is in the transcript"
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_handful_of_failed_calls_is_not_a_trend() {
        // Two rules at once, and both are about not crying wolf. A rate over
        // three calls is noise, so the floor holds; and errors are how a run
        // learns about its environment, so a rate under the bar is silence
        // rather than a quieter finding.
        let home = home("trigger-tool-errors-quiet");
        trigger_file(&home, "morning", "");
        // Under the call floor, though every call failed.
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-14T07:00:00Z",
                "started_at": "2026-08-14T07:00:01Z",
                "status": "ok",
                "tool_calls": 3,
                "tool_errors": 3,
            }),
        );
        assert!(of(&examine(&home, utc(NOW)), "triggers").is_empty());

        // Over the floor, under the rate.
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-15T07:00:00Z",
                "started_at": "2026-08-15T07:00:01Z",
                "status": "ok",
                "tool_calls": 40,
                "tool_errors": 4,
            }),
        );
        assert!(of(&examine(&home, utc(NOW)), "triggers").is_empty());

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_retried_slot_takes_one_place_in_a_triggers_recent_runs() {
        // Four ordinary mornings, one that failed and was retried three
        // times, then a null run. The failed slot is one run of the five.
        let home = home("trigger-retried-slot");
        trigger_file(&home, "morning", "");
        for day in 10..14 {
            ledger_row(
                &home,
                &json!({
                    "trigger": "morning",
                    "slot": format!("2026-08-{day}T07:00:00Z"),
                    "started_at": format!("2026-08-{day}T07:00:01Z"),
                    "status": "ok",
                    "tool_calls": 8,
                    "tool_errors": 0,
                }),
            );
        }
        for (minute, attempt) in [(0, None), (5, Some(2)), (15, Some(3)), (30, Some(4))] {
            if minute == 5 {
                // Run by hand between attempts: it has no slot, and must
                // not split the slot's attempts into two places.
                ledger_row(
                    &home,
                    &json!({
                        "trigger": "morning",
                        "started_at": "2026-08-14T07:03:01Z",
                        "status": "error",
                        "manual": true,
                        "tool_calls": 0,
                        "tool_errors": 0,
                    }),
                );
            }
            let mut row = json!({
                "trigger": "morning",
                "slot": "2026-08-14T07:00:00Z",
                "started_at": format!("2026-08-14T07:{minute:02}:01Z"),
                "status": "error",
                "tool_calls": 0,
                "tool_errors": 0,
            });
            if let Some(n) = attempt {
                row["attempt"] = json!(n);
            }
            ledger_row(&home, &row);
        }
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-15T07:00:00Z",
                "started_at": "2026-08-15T07:00:01Z",
                "status": "ok",
                "tool_calls": 0,
                "tool_errors": 0,
            }),
        );
        let findings = examine(&home, utc(NOW));
        let triggers = of(&findings, "triggers");
        assert_eq!(triggers.len(), 1, "{findings:#?}");
        assert!(
            triggers[0].summary.contains("did no work"),
            "{}",
            triggers[0].summary
        );
    }

    #[test]
    fn pause_is_a_fact_with_a_resume_command_even_without_a_schedule() {
        let home = home("trigger-pause");
        let root = home.join("triggers");
        let store = crate::trigger::TriggerStore::open(&root).unwrap();
        let pause = store.pause().unwrap();
        let findings = check_triggers(&root, utc(NOW), None);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].summary, pause.to_string());
        assert_eq!(findings[0].severity, Severity::Attention);
        assert!(findings[0].detail.contains("mecha trigger resume"));
        std::fs::write(root.join("pause.json"), "bad").unwrap();
        assert!(check_triggers(&root, utc(NOW), None)[0]
            .summary
            .contains("Cannot read"));
        store.resume().unwrap();
        assert!(check_triggers(&root, utc(NOW), None).is_empty());
    }

    #[test]
    fn a_trigger_that_stopped_doing_anything_is_reported() {
        // The null run. Status `ok`, schedule advanced, answer delivered, and
        // no work done — invisible in every signal the ledger carried before.
        let home = home("trigger-stopped-working");
        trigger_file(&home, "morning", "");
        for day in 10..14 {
            ledger_row(
                &home,
                &json!({
                    "trigger": "morning",
                    "slot": format!("2026-08-{day}T07:00:00Z"),
                    "started_at": format!("2026-08-{day}T07:00:01Z"),
                    "status": "ok",
                    "tool_calls": 8,
                    "tool_errors": 0,
                }),
            );
        }
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-14T07:00:00Z",
                "started_at": "2026-08-14T07:00:01Z",
                "status": "ok",
                "summary": "nothing to report",
                "quiet_token": true,
                "tool_denied": 0,
                "tool_calls": 0,
                "tool_errors": 0,
            }),
        );

        let findings = examine(&home, utc(NOW));
        let triggers = of(&findings, "triggers");
        assert_eq!(triggers.len(), 1, "{findings:#?}");
        assert!(
            triggers[0].summary.contains("did no work"),
            "{}",
            triggers[0].summary
        );
        assert!(triggers[0].detail.contains("made 32"));

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_trigger_that_never_needed_tools_is_not_broken_for_not_using_them() {
        // The reason this is measured against the trigger's own history and
        // never an absolute floor: a prompt that needs no tools makes zero
        // calls every morning, and calling that broken would be wrong about
        // the healthiest trigger on the machine.
        let home = home("trigger-never-used-tools");
        trigger_file(&home, "haiku", "");
        for day in 10..15 {
            ledger_row(
                &home,
                &json!({
                    "trigger": "haiku",
                    "slot": format!("2026-08-{day}T07:00:00Z"),
                    "started_at": format!("2026-08-{day}T07:00:01Z"),
                    "status": "ok",
                    "tool_calls": 0,
                    "tool_errors": 0,
                }),
            );
        }
        assert!(of(&examine(&home, utc(NOW)), "triggers").is_empty());

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_failed_run_that_did_no_work_is_reported_once_not_twice() {
        // An errored run already has a finding naming the error. Reporting the
        // absence of work on top of it would be two findings for one fact,
        // and a reader who has to decide which of two rows is the real one is
        // reading a worse report than one row.
        let home = home("trigger-failed-no-work");
        trigger_file(&home, "morning", "");
        for day in 10..14 {
            ledger_row(
                &home,
                &json!({
                    "trigger": "morning",
                    "slot": format!("2026-08-{day}T07:00:00Z"),
                    "started_at": format!("2026-08-{day}T07:00:01Z"),
                    "status": "ok",
                    "tool_calls": 8,
                    "tool_errors": 0,
                }),
            );
        }
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-14T07:00:00Z",
                "started_at": "2026-08-14T07:00:01Z",
                "status": "error",
                "error": "provider unreachable",
                "tool_calls": 0,
                "tool_errors": 0,
            }),
        );

        let triggers = of(&examine(&home, utc(NOW)), "triggers")
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(triggers.len(), 1, "{triggers:#?}");
        assert!(triggers[0].detail.contains("provider unreachable"));

        let _ = std::fs::remove_dir_all(&home);
    }

    /// The regression this pins: a corrupt transcript was invisible from
    /// every surface at once — `Session::list` skips it "quietly",
    /// `sessions appraise` counts it nowhere, and doctor said "nothing
    /// wrong". Every reader stays best-effort; doctor is the one whose job
    /// is the store itself, so the skip count surfaces here.
    #[test]
    fn an_unreadable_transcript_is_a_finding_not_an_empty_queue() {
        let home = home("runs-unreadable");
        let dir = home.join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("20260828T000000-torn.jsonl"), "not json\n").unwrap();

        let all = examine(&home, utc(NOW));
        let findings = of(&all, "runs");
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert!(
            findings[0].summary.contains("unreadable") && findings[0].summary.contains('1'),
            "{}",
            findings[0].summary
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    /// Write `n` runs of one model into the session store, so the
    /// population checks have something to be a population of.
    fn runs_in(
        home: &Path,
        model: &str,
        n: usize,
        stats: impl Fn(usize) -> crate::session::RunStats,
    ) {
        let dir = home.join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..n {
            let session = crate::session::Session::create(
                &dir,
                crate::session::SessionMeta {
                    // The model rides in the id: two calls to this helper
                    // in one test must not collide, or the second silently
                    // rewrites the first's transcripts and the fixture stops
                    // describing what the test says it does.
                    id: format!("2026080{}T00000{i:03}-{model}", 1 + i % 9),
                    created_at: utc(NOW),
                    provider: "local".into(),
                    model: model.to_string(),
                    workspace: std::path::PathBuf::from("/tmp"),
                    title: None,
                    kind: None,
                },
            )
            .unwrap();
            session
                .append(&crate::session::Record::Outcome(stats(i)))
                .unwrap();
        }
    }

    fn run_stats(
        calls: u32,
        errors: u32,
        ended_failed: bool,
        cause: crate::agent::StopCause,
    ) -> crate::session::RunStats {
        crate::session::RunStats {
            tool_calls: calls,
            tool_errors: errors,
            ended_on_failed_call: ended_failed,
            stop_cause: Some(cause),
            ..Default::default()
        }
    }

    #[test]
    fn a_model_that_keeps_finishing_over_failures_is_reported() {
        use crate::agent::StopCause;
        let home = home("runs-ended-on-failure");
        // A third of runs end over a failure; everything else is healthy.
        runs_in(&home, "tiny-local", 30, |i| {
            run_stats(6, 0, i % 3 == 0, StopCause::Completed)
        });

        let all = examine(&home, utc(NOW));
        let findings = of(&all, "runs");
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert!(
            findings[0].summary.contains("tiny-local"),
            "{}",
            findings[0].summary
        );
        assert!(
            findings[0].summary.contains("33%"),
            "{}",
            findings[0].summary
        );
        assert_eq!(
            findings[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "sessions", "health", "--days", "30"],
            "reading is the remedy; doctor never decides what to change"
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_cancelled_run_is_not_the_harness_cutting_it_short() {
        use crate::agent::StopCause;
        // A person pressing Ctrl-C is the system working, and counting it
        // would make an attentive user look like a problem.
        let home = home("runs-interrupted");
        runs_in(&home, "tiny-local", 30, |_| {
            run_stats(6, 0, false, StopCause::Interrupted)
        });
        let findings = examine(&home, utc(NOW));
        assert!(of(&findings, "runs").is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_turn_ceiling_stopping_a_quarter_of_runs_is_a_finding() {
        use crate::agent::StopCause;
        let home = home("runs-max-turns");
        runs_in(&home, "tiny-local", 30, |_| {
            run_stats(6, 0, false, StopCause::MaxTurns)
        });
        let all = examine(&home, utc(NOW));
        let findings = of(&all, "runs");
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert!(
            findings[0].summary.contains("cut"),
            "{}",
            findings[0].summary
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_thin_sample_of_one_model_says_nothing_about_it() {
        use crate::agent::StopCause;
        // Every run terrible, and still silent: nineteen runs is not a
        // population, and unknown is not a finding.
        let home = home("runs-thin");
        runs_in(&home, "tiny-local", 19, |_| {
            run_stats(6, 6, true, StopCause::MaxTurns)
        });
        let all = examine(&home, utc(NOW));
        assert!(of(&all, "runs").is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_bad_model_does_not_drag_a_good_one_into_a_finding() {
        use crate::agent::StopCause;
        // The reason rates split: blended, these two average to a rate that
        // describes neither, and a threshold on it names the wrong model.
        let home = home("runs-two-models");
        runs_in(&home, "steady", 25, |_| {
            run_stats(10, 0, false, StopCause::Completed)
        });
        runs_in(&home, "flaky", 25, |_| {
            run_stats(10, 9, false, StopCause::Completed)
        });

        let all = examine(&home, utc(NOW));
        let findings = of(&all, "runs");
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert!(
            findings[0].summary.contains("flaky"),
            "{}",
            findings[0].summary
        );
        assert!(
            !findings[0].summary.contains("steady"),
            "the healthy model was named in a finding about the other one"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_ledger_written_before_the_counts_existed_reports_nothing() {
        // Not a perfect score, and not a division by zero: no data is not a
        // finding, which is the rule the whole module runs on.
        let home = home("trigger-tool-errors-bare");
        trigger_file(&home, "morning", "");
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-14T07:00:00Z",
                "started_at": "2026-08-14T07:00:01Z",
                "status": "ok",
            }),
        );
        assert!(of(&examine(&home, utc(NOW)), "triggers").is_empty());

        let _ = std::fs::remove_dir_all(&home);
    }

    /// A trigger whose optional `serves` names a charter line that no longer
    /// exists is refused by `TriggerStore` at load and so never fires; the
    /// doctor must say so. On the old tree the bare TOML parse accepted it
    /// and reported nothing.
    #[test]
    fn a_trigger_serving_a_missing_charter_line_is_reported_as_not_firing() {
        let home = home("trigger-serves-missing");
        std::fs::write(
            home.join("charter.toml"),
            "[[line]]\nid = \"protect-my-attention\"\ntext = \"Protect my attention.\"\n",
        )
        .unwrap();
        trigger_file(&home, "morning", "serves = \"charter:no-such-line\"\n");
        trigger_file(
            &home,
            "evening",
            "serves = \"charter:protect-my-attention\"\n",
        );
        let findings = examine(&home, utc(NOW));
        let broken: Vec<_> = of(&findings, "triggers")
            .into_iter()
            .filter(|f| f.summary.contains("will not load"))
            .collect();
        assert_eq!(broken.len(), 1, "{findings:#?}");
        assert!(broken[0].summary.contains("morning"), "{findings:#?}");
        let remedy = broken[0]
            .remedy
            .as_ref()
            .expect("names the one verb that still opens it");
        assert_eq!(remedy.argv, ["mecha", "trigger", "edit", "morning"]);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A browser VM no run holds is a finding with its delete as the
    /// remedy, whether its owner is gone or cannot be read; a live run's VM
    /// and a VM that is not mecha's are not.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_browser_vm_no_run_holds_is_reported_and_never_deleted() {
        use crate::browser::vm::{parse_list, LABEL_PID, LABEL_STARTED, NAME_PREFIX};
        let list = format!(
            r#"[
              {{"id": "{p}gone", "configuration": {{"labels": {{"{lp}": "41", "{ls}": "1.000001"}}}}}},
              {{"id": "{p}live", "configuration": {{"labels": {{"{lp}": "42", "{ls}": "2.000002"}}}}}},
              {{"id": "{p}unlabelled", "configuration": {{"labels": {{}}}}}},
              {{"id": "someone-elses", "configuration": {{"labels": {{}}}}}}
            ]"#,
            p = NAME_PREFIX,
            lp = LABEL_PID,
            ls = LABEL_STARTED
        );
        let listed = parse_list(&list).unwrap();
        let f = browser_vm_findings(
            Path::new("/usr/local/bin/container"),
            &listed,
            |pid| pid == 42,
            |pid| (pid == 42).then(|| "2.000002".to_string()),
        );
        let said: Vec<&str> = f.iter().map(|f| f.summary.as_str()).collect();
        assert_eq!(
            said,
            [
                format!("browser VM `{NAME_PREFIX}gone` outlived its run").as_str(),
                format!("browser VM `{NAME_PREFIX}unlabelled` is left running").as_str(),
            ]
        );
        assert!(f.iter().all(|f| f.severity == Severity::Attention
            && f.remedy.as_ref().unwrap().argv[1..3] == ["delete", "--force"]));
    }

    /// A configured path that does not exist yet, reached through a symlink
    /// the home resolves past, still counts — macOS's `/var` → `/private/var`
    /// hid it in CI; a symlinked home shows the same thing on Linux.
    #[cfg(unix)]
    #[test]
    fn a_mount_through_a_symlink_to_a_missing_guard_dir_is_still_reported() {
        use crate::sandbox::{Backend, SandboxConfig};
        let base = std::env::temp_dir().join(format!(
            "mecha-doctor-symlink-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let real = base.join("real");
        std::fs::create_dir_all(real.join("home")).unwrap();
        std::os::unix::fs::symlink(&real, base.join("link")).unwrap();
        let home = base.join("link").join("home");
        let confined = SandboxConfig {
            kind: Backend::Bwrap,
            readable: vec![home.join("closures")],
            ..SandboxConfig::default()
        };
        let f = check_shell_confinement(&confined, &home);
        assert_eq!(f.len(), 1, "{f:#?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_sandbox_mounting_the_home_is_reported_and_the_stock_default_is_not() {
        use crate::sandbox::{Backend, SandboxConfig};
        let home = home("shell-confinement");
        // The default config: no finding, so `doctor` can exit 0 on a stock
        // install (review of #294).
        assert!(check_shell_confinement(&SandboxConfig::default(), &home).is_empty());
        let unconfined = SandboxConfig {
            kind: Backend::None,
            ..SandboxConfig::default()
        };
        assert!(check_shell_confinement(&unconfined, &home).is_empty());

        let mut confined = SandboxConfig {
            kind: Backend::Bwrap,
            ..SandboxConfig::default()
        };
        assert!(check_shell_confinement(&confined, &home).is_empty());
        // Parts of the home meant for a run are not the guard's stores.
        confined.readable.push(home.join("bundles"));
        confined.writable.push(home.join("work"));
        assert!(
            check_shell_confinement(&confined, &home).is_empty(),
            "work/ and bundles/ are not what the guard reads"
        );
        let mut inside = confined.clone();
        inside.readable.push(home.join("closures"));
        let f = check_shell_confinement(&inside, &home);
        assert_eq!(f.len(), 1, "{f:#?}");
        confined.readable.push(home.parent().unwrap().to_path_buf());
        let f = check_shell_confinement(&confined, &home);
        assert_eq!(f.len(), 1, "{f:#?}");
        assert!(f[0].summary.contains("mounts the mecha home"), "{f:#?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_disabled_trigger_is_nobody_s_emergency() {
        let home = home("trigger-disabled");
        trigger_file(&home, "morning", "enabled = false\n");
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "started_at": "2026-08-14T07:00:01Z",
                "status": "error",
                "error": "boom",
            }),
        );
        let findings = examine(&home, utc(NOW));
        assert!(of(&findings, "triggers").is_empty(), "{findings:#?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_catch_up_trigger_whose_slots_stopped_advancing_names_the_daemon() {
        let home = home("trigger-stale");
        trigger_file(&home, "morning", "");
        // Last accounted slot five days ago; daily at 07:00 UTC, so slots on
        // the 10th..14th are all unaccounted — far more than two.
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-09T07:00:00Z",
                "started_at": "2026-08-09T07:00:01Z",
                "status": "ok",
            }),
        );

        let findings = examine(&home, utc(NOW));
        let triggers = of(&findings, "triggers");
        assert_eq!(triggers.len(), 1, "{findings:#?}");
        assert_eq!(triggers[0].severity, Severity::Attention);
        assert!(triggers[0].summary.contains("missed more than two slots"));
        assert!(
            triggers[0].detail.contains("daemon"),
            "{}",
            triggers[0].detail
        );
        assert!(
            triggers[0].remedy.is_none(),
            "running the trigger would not restart the scheduler"
        );

        // A current ledger is healthy: this morning's 07:00 accounted for.
        ledger_row(
            &home,
            &json!({
                "trigger": "morning",
                "slot": "2026-08-14T07:00:00Z",
                "started_at": "2026-08-14T07:00:01Z",
                "status": "ok",
            }),
        );
        let findings = examine(&home, utc(NOW));
        assert!(of(&findings, "triggers").is_empty(), "{findings:#?}");

        let _ = std::fs::remove_dir_all(&home);
    }

    /// The observer rule, which matters most: one poisoned store must not
    /// suppress what the other checks found — and must itself be reported.
    #[cfg(unix)]
    #[test]
    fn one_poisoned_store_does_not_suppress_the_others() {
        use std::os::unix::fs::PermissionsExt;
        // Root reads through 0o000 like it is not there, and the test would
        // be vacuous.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }

        let home = home("poisoned");
        write_marker(&home, "personal", &valid_marker());
        let outbox = home.join("outbox");
        std::fs::create_dir_all(&outbox).unwrap();
        std::fs::set_permissions(&outbox, std::fs::Permissions::from_mode(0o000)).unwrap();

        let findings = examine(&home, utc(NOW));

        // Restore before asserting, so a failure can still clean up.
        std::fs::set_permissions(&outbox, std::fs::Permissions::from_mode(0o700)).unwrap();

        let mail = of(&findings, "mail");
        assert_eq!(mail.len(), 1, "the mail finding survived: {findings:#?}");
        assert_eq!(mail[0].severity, Severity::Broken);
        let broken_store = of(&findings, "outbox");
        assert_eq!(broken_store.len(), 1, "{findings:#?}");
        assert!(
            broken_store[0].summary.starts_with("store unreadable:"),
            "{}",
            broken_store[0].summary
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    /// Finding-6 drift pin, reader half. Twin test (same golden bytes):
    /// `mecha_mail::token::tests::record_auth_error_serialises_the_golden_marker_byte_for_byte`
    /// in mecha-mail/src/token.rs — the crates share no types on purpose
    /// (the seam is a file of JSON), so a field rename on either side would
    /// pass both suites separately and silently kill this finding at
    /// runtime. If this literal changes, change the twin's too.
    #[test]
    fn the_golden_marker_literal_parses_into_the_dead_auth_finding() {
        const GOLDEN: &str = r#"{
  "at": "2026-08-11T09:00:00Z",
  "message": "account `personal`: refresh token expired or revoked — run `mecha-mail auth personal --provider google` (invalid_grant: Token has been revoked.)"
}"#;
        let home = home("golden-marker");
        write_marker(&home, "personal", GOLDEN);

        let findings = examine(&home, utc(NOW));
        let mail = of(&findings, "mail");
        assert_eq!(mail.len(), 1, "{findings:#?}");
        assert_eq!(mail[0].severity, Severity::Broken);
        assert!(
            mail[0].detail.contains("since 2026-08-11T09:00:00Z"),
            "the marker's `at` must reach the detail: {}",
            mail[0].detail
        );
        assert!(
            mail[0]
                .detail
                .contains("run `mecha-mail auth personal --provider google`"),
            "the marker's `message` must reach the detail: {}",
            mail[0].detail
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn findings_sort_broken_first() {
        let mut findings = vec![
            Finding {
                component: "outbox".into(),
                severity: Severity::Attention,
                summary: "stale".into(),
                detail: String::new(),
                remedy: None,
            },
            Finding {
                component: "mail".into(),
                severity: Severity::Broken,
                summary: "dead".into(),
                detail: String::new(),
                remedy: None,
            },
        ];
        sort(&mut findings);
        assert_eq!(findings[0].severity, Severity::Broken);
    }

    #[test]
    fn an_empty_home_is_healthy() {
        let home = home("empty");
        assert!(examine(&home, utc(NOW)).is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    // --- graph nightly silence ---

    /// A graph store nested inside a unique scratch dir, so no test plants a
    /// `.mecha-graph` beside another test's home in the shared temp dir.
    fn graph_store(name: &str) -> PathBuf {
        let store = home(name).join(".mecha-graph");
        std::fs::create_dir_all(store.join("logs")).unwrap();
        store
    }

    fn nightly_log(store: &Path, file: &str) {
        std::fs::write(store.join("logs").join(file), "ran\n").unwrap();
    }

    // NOW is 2026-08-14: a 08-12 log is two days quiet (stale), 08-13 is
    // yesterday (the newest a healthy quiet morning can show).

    #[test]
    fn a_graph_nightly_that_stopped_writing_logs_is_a_finding() {
        let store = graph_store("graph-stale");
        nightly_log(&store, "nightly-20260812.log");
        let findings = check_graph_nightly(&store, utc(NOW));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].component, "graph");
        assert_eq!(findings[0].severity, Severity::Attention);
        assert!(
            findings[0].summary.contains("2 days"),
            "{}",
            findings[0].summary
        );
        assert!(
            findings[0].detail.contains("nightly-20260812.log"),
            "{}",
            findings[0].detail
        );
    }

    #[test]
    fn yesterdays_log_is_healthy_because_todays_slot_may_not_have_fired() {
        let store = graph_store("graph-yesterday");
        nightly_log(&store, "nightly-20260813.log");
        nightly_log(&store, "mecha-nightly-20260813.log");
        assert!(check_graph_nightly(&store, utc(NOW)).is_empty());
    }

    /// The two families age independently: the sweep running every night must
    /// not vouch for the vet/gossip half — that is exactly how 2026-08-17
    /// stayed invisible.
    #[test]
    fn each_nightly_family_is_judged_alone() {
        let store = graph_store("graph-split");
        nightly_log(&store, "nightly-20260814.log");
        nightly_log(&store, "mecha-nightly-20260811.log");
        let findings = check_graph_nightly(&store, utc(NOW));
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].summary.contains("mecha-nightly"),
            "{}",
            findings[0].summary
        );
    }

    /// The `nightly-` scan must not claim `mecha-nightly-` files as its own:
    /// a fresh mecha-nightly log would otherwise hide a dead sweep.
    #[test]
    fn the_shorter_prefix_does_not_claim_the_longer_familys_logs() {
        let store = graph_store("graph-prefix");
        nightly_log(&store, "mecha-nightly-20260814.log");
        nightly_log(&store, "nightly-20260810.log");
        let findings = check_graph_nightly(&store, utc(NOW));
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].detail.contains("nightly-20260810.log"),
            "{}",
            findings[0].detail
        );
    }

    /// Absence is "not installed", never a finding — a missing store, an
    /// empty log directory, and names that parse to no date all stay quiet.
    #[test]
    fn a_graph_that_never_ran_is_not_a_finding() {
        let missing = home("graph-missing").join(".mecha-graph");
        assert!(check_graph_nightly(&missing, utc(NOW)).is_empty());

        let empty = graph_store("graph-empty");
        assert!(check_graph_nightly(&empty, utc(NOW)).is_empty());

        let odd = graph_store("graph-odd-names");
        nightly_log(&odd, "nightly-garbage.log");
        nightly_log(&odd, "gossip-20260812.jsonl");
        assert!(check_graph_nightly(&odd, utc(NOW)).is_empty());
    }

    /// The examine wiring: the store is found as the home's hidden sibling.
    #[test]
    fn examine_reads_the_graph_store_beside_the_home() {
        let scratch = home("graph-sibling");
        let mecha_home = scratch.join(".mecha");
        std::fs::create_dir_all(&mecha_home).unwrap();
        let store = scratch.join(".mecha-graph");
        std::fs::create_dir_all(store.join("logs")).unwrap();
        nightly_log(&store, "nightly-20260810.log");
        let findings = examine(&mecha_home, utc(NOW));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].component, "graph");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_malformed_charter_is_broken_and_names_the_remedy() {
        let home = home("charter-broken");
        std::fs::write(
            home.join("charter.toml"),
            "[[line]]\nid = \"a\"\ntext = \"one\"\n[[line]]\nid = \"a\"\ntext = \"two\"\n",
        )
        .unwrap();

        let findings = check_charter(&home.join("charter.toml"));
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert_eq!(findings[0].severity, Severity::Broken);
        assert!(
            findings[0].detail.contains("used more than once"),
            "{}",
            findings[0].detail
        );
        assert_eq!(
            findings[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "charter"]
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_charter_over_budget_is_attention_not_broken_and_still_named_loaded() {
        let home = home("charter-over-budget");
        let long = "x".repeat(3000);
        std::fs::write(
            home.join("charter.toml"),
            format!("[[line]]\nid = \"only\"\ntext = \"{long}\"\n"),
        )
        .unwrap();

        let findings = check_charter(&home.join("charter.toml"));
        assert_eq!(findings.len(), 1, "{findings:#?}");
        // Attention, not Broken: the document is valid and still loads in
        // full — it only costs more of the prefix than argued.
        assert_eq!(findings[0].severity, Severity::Attention);
        assert!(
            findings[0].summary.contains("budget"),
            "{}",
            findings[0].summary
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_healthy_charter_and_a_missing_one_are_both_silent() {
        let home = home("charter-healthy");
        assert!(
            check_charter(&home.join("charter.toml")).is_empty(),
            "no file at all"
        );

        std::fs::write(
            home.join("charter.toml"),
            "[[line]]\nid = \"a\"\ntext = \"protect the owner\"\n",
        )
        .unwrap();
        assert!(check_charter(&home.join("charter.toml")).is_empty());

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_genuinely_empty_charter_file_is_flagged_not_silent() {
        // A file that exists and parses cleanly (a comment, or nothing at
        // all) to zero `[[line]]` entries — as opposed to a typo'd table
        // name, which `RawCharter`'s `deny_unknown_fields` now turns into a
        // load error instead, covered by the next test.
        let home = home("charter-empty-comment");
        std::fs::write(home.join("charter.toml"), "# no priorities written yet\n").unwrap();

        let findings = check_charter(&home.join("charter.toml"));
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert_eq!(findings[0].severity, Severity::Attention);
        assert!(
            findings[0].summary.contains("no lines"),
            "{}",
            findings[0].summary
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_directory_at_the_charter_path_is_broken_not_silently_absent() {
        // `is_file()` would read this as "nothing written yet" and stay
        // silent; `exists()` lets it reach `Charter::load`, whose
        // `read_to_string` fails on a directory with a real I/O error rather
        // than `NotFound`.
        let home = home("charter-is-a-directory");
        std::fs::create_dir_all(home.join("charter.toml")).unwrap();

        let findings = check_charter(&home.join("charter.toml"));
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert_eq!(findings[0].severity, Severity::Broken);

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_typo_d_table_name_beside_a_real_line_is_broken_not_silently_short() {
        let home = home("charter-typo-table");
        std::fs::write(
            home.join("charter.toml"),
            "[[line]]\nid = \"a\"\ntext = \"one\"\n\n[[lines]]\nid = \"b\"\ntext = \"two\"\n",
        )
        .unwrap();

        let findings = check_charter(&home.join("charter.toml"));
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert_eq!(findings[0].severity, Severity::Broken);

        let _ = std::fs::remove_dir_all(&home);
    }
    // --- the owner's setpoints (§11.1's readings phase) ---------------------

    fn charter_with(dir: &Path, sensor_toml: &str) {
        std::fs::write(
            dir.join("charter.toml"),
            format!(
                "[[line]]\nid = \"waits\"\ntext = \"Keep what waits on me short.\"\n{sensor_toml}"
            ),
        )
        .unwrap();
    }

    /// Where a charter line names a setpoint the doctor reads against the
    /// owner's number and says which line; without one, the harness's 48h
    /// stands — a 20-hour-old draft is stuck under the first and fine under
    /// the second, which is what makes this fail on the old behaviour.
    #[test]
    fn a_stuck_draft_is_judged_against_the_owners_setpoint_where_a_line_names_one() {
        let dir = home("outbox-owner-setpoint");
        pending_item(&dir, "20260813-160000-aaa", "2026-08-13T16:00:00Z", None);

        let none = examine(&dir, utc(NOW));
        assert!(of(&none, "outbox").is_empty(), "{none:#?}");

        charter_with(
            &dir,
            "[line.sensor]\nkind = \"outbox_age\"\nsetpoint = \"12h\"\n",
        );
        let findings = examine(&dir, utc(NOW));
        let outbox = of(&findings, "outbox");
        assert_eq!(outbox.len(), 1, "{findings:#?}");
        assert_eq!(
            outbox[0].summary,
            "1 draft pending for more than 12h (charter line `waits`)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same rule on the other two stores: the question and the request
    /// walkers read the owner's `question_latency` and `request_closure`.
    #[test]
    fn questions_and_requests_read_the_owners_setpoints_too() {
        let dir = home("owner-setpoints-q-r");
        // Six hours old: within the harness's 24h and 72h, past the owner's 1h.
        question(&dir, "q-1", "2026-08-14T06:00:00Z", crate::questions::OPEN);
        request(&dir, 7, "extracted", "2026-08-14T06:00:00Z");
        let none = examine(&dir, utc(NOW));
        assert!(of(&none, "questions").is_empty(), "{none:#?}");
        assert!(of(&none, "frontdoor").is_empty(), "{none:#?}");

        std::fs::write(
            dir.join("charter.toml"),
            "[[line]]\nid = \"answer\"\ntext = \"Answer fast.\"\n[line.sensor]\nkind = \"question_latency\"\nsetpoint = \"1h\"\n\n\
             [[line]]\nid = \"close\"\ntext = \"Close requests.\"\n[line.sensor]\nkind = \"request_closure\"\nsetpoint = \"1h\"\n",
        )
        .unwrap();
        let findings = examine(&dir, utc(NOW));
        let q = of(&findings, "questions");
        assert_eq!(q.len(), 1, "{findings:#?}");
        assert!(
            q[0].summary
                .contains("more than 1h (charter line `answer`)"),
            "{}",
            q[0].summary
        );
        let r = of(&findings, "frontdoor");
        assert_eq!(r.len(), 1, "{findings:#?}");
        assert!(
            r[0].summary.contains("more than 1h (charter line `close`)"),
            "{}",
            r[0].summary
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// How many drafts may wait has no harness constant behind it, so the
    /// count finding exists only where the owner wrote a number.
    #[test]
    fn a_count_setpoint_fires_only_where_the_charter_names_one() {
        let dir = home("outbox-count-setpoint");
        pending_item(&dir, "20260814-110000-aaa", "2026-08-14T11:00:00Z", None);
        pending_item(&dir, "20260814-110000-bbb", "2026-08-14T11:00:00Z", None);
        assert!(of(&examine(&dir, utc(NOW)), "outbox").is_empty());

        charter_with(
            &dir,
            "[line.sensor]\nkind = \"outbox_waiting\"\nsetpoint = 1\n",
        );
        let findings = examine(&dir, utc(NOW));
        let outbox = of(&findings, "outbox");
        assert_eq!(outbox.len(), 1, "{findings:#?}");
        assert_eq!(
            outbox[0].summary,
            "2 drafts pending, past the 1 setpoint on charter line `waits`"
        );
        assert_eq!(outbox[0].severity, Severity::Attention);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One session per run, newest last, each recording the given readings.
    fn runs_reading(dir: &Path, readings: Vec<Option<crate::reading::Reading>>) {
        runs_recording(
            dir,
            readings
                .into_iter()
                .map(|r| r.map(|r| (r, None, false)))
                .collect(),
        );
    }

    /// [`runs_reading`], with each row's per-item reading and withdrawal.
    #[allow(clippy::type_complexity)]
    fn runs_recording(
        dir: &Path,
        readings: Vec<Option<(crate::reading::Reading, Option<crate::reading::Items>, bool)>>,
    ) {
        use crate::session::{Record, RunStats, Session, SessionMeta};
        for (i, recorded) in readings.into_iter().enumerate() {
            let stamp = format!("2026-08-01T00:{:02}:00Z", i);
            let s = Session::create(
                dir,
                SessionMeta {
                    id: format!("20260801T00{i:02}00-r"),
                    created_at: utc(&stamp),
                    provider: "local".into(),
                    model: "m".into(),
                    workspace: std::path::PathBuf::from("/tmp"),
                    title: None,
                    kind: None,
                },
            )
            .unwrap();
            let charter = recorded.map(|(reading, items, withdrawn)| {
                vec![crate::reading::LineReading {
                    line: "waits".into(),
                    kind: crate::charter::SensorKind::OutboxAge,
                    setpoint: "24h".into(),
                    reading,
                    items,
                    delta: None,
                    withdrawn,
                }]
            });
            s.append(&Record::Outcome(RunStats {
                homeostat: Some(crate::homeostat::Homeostat {
                    charter,
                    ..Default::default()
                }),
                ..Default::default()
            }))
            .unwrap();
        }
    }

    fn over() -> crate::reading::Reading {
        crate::reading::Reading::Observed {
            value: crate::reading::Observed::Seconds(200_000),
            over: true,
            excess: 0.5,
        }
    }

    /// Containment 5's second guard: a sensor past its setpoint on each of
    /// the last ten recorded runs is a finding. Nine is not; a row that
    /// read nothing is skipped rather than counted on either side; and a
    /// reading against a different setpoint spelling starts a fresh streak,
    /// because the record kept the setpoint for exactly this.
    #[test]
    fn a_sensor_past_its_setpoint_on_ten_consecutive_runs_is_saturated() {
        use crate::reading::{Reading, SATURATED_AFTER_RUNS};
        let sensor = "[line.sensor]\nkind = \"outbox_age\"\nsetpoint = \"24h\"\n";

        let dir = home("saturated-ten");
        charter_with(&dir, sensor);
        let mut readings: Vec<Option<Reading>> = vec![Some(over()); SATURATED_AFTER_RUNS];
        // Unread rows in the middle say nothing either way.
        readings.insert(3, Some(Reading::Unread));
        readings.insert(5, None);
        runs_reading(&dir.join("sessions"), readings);
        let findings = examine(&dir, utc(NOW));
        let charter = of(&findings, "charter");
        assert_eq!(charter.len(), 1, "{findings:#?}");
        assert_eq!(
            charter[0].summary,
            format!(
                "charter line `waits` has read past its 24h setpoint on each of the last {} runs",
                SATURATED_AFTER_RUNS
            )
        );
        assert_eq!(
            charter[0].remedy.as_ref().unwrap().argv,
            vec!["mecha", "charter"]
        );
        let _ = std::fs::remove_dir_all(&dir);

        let dir = home("saturated-nine");
        charter_with(&dir, sensor);
        runs_reading(
            &dir.join("sessions"),
            vec![Some(over()); SATURATED_AFTER_RUNS - 1],
        );
        assert!(of(&examine(&dir, utc(NOW)), "charter").is_empty());
        let _ = std::fs::remove_dir_all(&dir);

        // The newest run read nothing waiting: the streak is broken there.
        let dir = home("saturated-met");
        charter_with(&dir, sensor);
        let mut readings: Vec<Option<Reading>> = vec![Some(over()); SATURATED_AFTER_RUNS];
        readings.push(Some(Reading::Nothing));
        runs_reading(&dir.join("sessions"), readings);
        assert!(of(&examine(&dir, utc(NOW)), "charter").is_empty());
        let _ = std::fs::remove_dir_all(&dir);

        // The owner has since changed the setpoint: the recorded streak was
        // against `24h`, the charter now says `48h`, nothing matches.
        let dir = home("saturated-resp");
        charter_with(
            &dir,
            "[line.sensor]\nkind = \"outbox_age\"\nsetpoint = \"48h\"\n",
        );
        runs_reading(
            &dir.join("sessions"),
            vec![Some(over()); SATURATED_AFTER_RUNS],
        );
        assert!(of(&examine(&dir, utc(NOW)), "charter").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// S5's "reported once, naming the items": a saturated line whose runs
    /// kept recording it — withdrawn, as a run records a saturated line —
    /// is one finding, naming the stale items the newest run counted and
    /// saying the line is withheld from runs. Twenty saturated runs are
    /// still one finding, not two.
    #[test]
    fn a_saturated_line_is_one_finding_naming_its_stale_items() {
        use crate::reading::{Items, SATURATED_AFTER_RUNS};
        let dir = home("saturated-named");
        charter_with(
            &dir,
            "[line.sensor]\nkind = \"outbox_age\"\nsetpoint = \"24h\"\n",
        );
        let named = Items {
            waiting: 9,
            over: 7,
            oldest_secs: Some(200_000),
            stale: ["d1", "d2", "d3", "d4", "d5"].map(String::from).to_vec(),
            ..Default::default()
        };
        let mut rows = vec![Some((over(), None, false)); SATURATED_AFTER_RUNS];
        rows.extend(vec![
            Some((over(), Some(named.clone()), true));
            SATURATED_AFTER_RUNS
        ]);
        runs_recording(&dir.join("sessions"), rows);
        let findings = examine(&dir, utc(NOW));
        let charter = of(&findings, "charter");
        assert_eq!(charter.len(), 1, "{findings:#?}");
        assert!(
            charter[0].detail.ends_with(
                "runs no longer see this line until it reads within its setpoint again. As \
                 the newest of those runs read it, 7 of 9 item(s) sat past the setpoint: \
                 `d1`, `d2`, `d3`, `d4`, `d5` and 2 more."
            ),
            "{}",
            charter[0].detail
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The corpus kind, compared against the owner's rate over the run
    /// check's own scan — and silent under the run floor, like every rate.
    #[test]
    fn the_intervention_rate_is_read_off_the_corpus_against_the_owners_share() {
        use crate::agent::StopCause;
        use crate::session::{Record, RunStats, Session, SessionMeta};
        let write = |dir: &Path, n: usize| {
            for i in 0..n {
                let s = Session::create(
                    &dir.join("sessions"),
                    SessionMeta {
                        id: format!("20260801T00{i:02}00-r"),
                        created_at: utc(&format!("2026-08-01T00:{i:02}:00Z")),
                        provider: "local".into(),
                        model: "m".into(),
                        workspace: std::path::PathBuf::from("/tmp"),
                        title: None,
                        kind: None,
                    },
                )
                .unwrap();
                // Every other run was stopped by request: a 50% share.
                let cause = if i % 2 == 0 {
                    StopCause::Stopped
                } else {
                    StopCause::Completed
                };
                s.append(&Record::Outcome(RunStats {
                    stop_cause: Some(cause),
                    ..Default::default()
                }))
                .unwrap();
            }
        };
        let sensor = "[line.sensor]\nkind = \"intervention_rate\"\nsetpoint = \"20%\"\n";

        let dir = home("intervention-rate");
        charter_with(&dir, sensor);
        write(&dir, RUNS_MIN);
        let findings = examine(&dir, utc(NOW));
        let runs: Vec<_> = of(&findings, "runs")
            .into_iter()
            .filter(|f| f.summary.contains("stepped into"))
            .collect();
        assert_eq!(runs.len(), 1, "{findings:#?}");
        assert_eq!(
            runs[0].summary,
            format!(
                "you stepped into 50% of the last {RUNS_MIN} runs, past the 20% setpoint on charter line `waits`"
            )
        );
        let _ = std::fs::remove_dir_all(&dir);

        // Under the floor: a share of a handful is noise.
        let dir = home("intervention-rate-few");
        charter_with(&dir, sensor);
        write(&dir, RUNS_MIN - 1);
        assert!(!of(&examine(&dir, utc(NOW)), "runs")
            .iter()
            .any(|f| f.summary.contains("stepped into")));
        let _ = std::fs::remove_dir_all(&dir);

        // No charter line: the rate is nobody's number, and nothing fires.
        let dir = home("intervention-rate-no-line");
        write(&dir, RUNS_MIN);
        assert!(!of(&examine(&dir, utc(NOW)), "runs")
            .iter()
            .any(|f| f.summary.contains("stepped into")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod proposal_review_tests {
    use super::*;

    fn store_at(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir()
            .join("mecha-doctor-proposals")
            .join(format!("{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("proposals")).unwrap();
        dir
    }

    fn write_proposal(root: &Path, id: &str, created: &str, before: &[&str], reflexions: usize) {
        let p = serde_json::json!({
            "id": id,
            "domain": "behavior",
            "status": "pending",
            "reflexion_ids": (0..reflexions).map(|i| format!("r-{i}")).collect::<Vec<_>>(),
            "rules_before": before.iter().map(|t| serde_json::json!({"text": t})).collect::<Vec<_>>(),
            "rules": [{"text": "a new rule"}],
            "evidence": "e",
            "created_at": created,
            "resolved_at": null,
            "reason": null,
        });
        std::fs::write(
            root.join("proposals").join(format!("{id}.json")),
            serde_json::to_string(&p).unwrap(),
        )
        .unwrap();
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-08-29T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    /// **Doctor's staleness test must be `proposals accept`'s**, or it tells
    /// the owner to supersede a proposal that would have applied fine.
    ///
    /// Fails on the old behaviour: that compared an order-insensitive set of
    /// *active* rule texts, so a rewrite that reordered the same rules read as
    /// unchanged here and as changed by `accept`, and a rule merely disabled
    /// read as unchanged here and as changed there.
    #[test]
    fn the_stale_predicate_matches_accepts() {
        let r = |text: &str, enabled: bool| crate::learning::Rule {
            text: text.into(),
            enabled,
            ..Default::default()
        };
        let base = vec![r("alpha", true), r("beta", true)];

        assert!(same_rules_as_accept(&base, &base.clone()));
        // Order is part of it — a set comparison would call this unchanged.
        assert!(!same_rules_as_accept(
            &base,
            &[r("beta", true), r("alpha", true)]
        ));
        // So is `enabled` — an active-only filter would drop the disabled one
        // from both sides and call these equal.
        assert!(!same_rules_as_accept(
            &base,
            &[r("alpha", true), r("beta", false)]
        ));
        assert!(!same_rules_as_accept(&base, &[r("alpha", true)]));
    }

    /// **Doctor must not bring a learning store into being.** Reporting on a
    /// machine that has never learned anything must leave it looking like a
    /// machine that has never learned anything.
    #[test]
    fn checking_an_absent_store_creates_nothing() {
        let root =
            std::env::temp_dir().join(format!("mecha-doctor-nostore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // An absent store reads as an empty rule set — a fact — rather than
        // as unknown, and reading it creates nothing.
        assert!(read_learned_rules(&root, "behavior").is_some_and(|r| r.is_empty()));
        assert!(
            !root.exists(),
            "reading rules must not create the store directory"
        );
    }

    /// **A queue nobody has answered is a finding.** Before this, review
    /// latency was invisible: the starved-learner check next door measures
    /// origin exclusion, so four proposals sitting six days while `learn`
    /// skipped every night read exactly like a healthy loop.
    #[test]
    fn an_unreviewed_queue_is_reported_with_what_it_is_holding() {
        let root = store_at("stale");
        write_proposal(&root, "p-old", "2026-08-23T12:00:00Z", &[], 10);

        let out = check_proposal_review(&root, &root.join("no-sessions"), now());
        assert_eq!(out.len(), 1, "one latency finding: {out:?}");
        assert!(out[0].summary.contains("6 day(s)"), "{}", out[0].summary);
        assert!(
            out[0].summary.contains("holding 10 reflection(s)"),
            "the cost is the held evidence, not the count of proposals: {}",
            out[0].summary
        );
    }

    /// A proposal staged last night is ordinary, not a finding — or the check
    /// fires every morning and trains the reader to skip the component.
    #[test]
    fn a_fresh_proposal_is_not_a_finding() {
        let root = store_at("fresh");
        write_proposal(&root, "p-new", "2026-08-29T03:30:00Z", &[], 4);
        assert!(check_proposal_review(&root, &root.join("no-sessions"), now()).is_empty());
    }

    /// A proposal measured against rules that have since moved is not a
    /// decision waiting on anyone — `accept` would refuse it. Reported
    /// separately, because its remedy is exact where latency's is a judgement.
    #[test]
    fn an_unappliable_proposal_is_named_with_the_verb_that_frees_it() {
        let root = store_at("unappliable");
        // Live rules are empty (no rules file), so a proposal measured against
        // a non-empty baseline can no longer be applied.
        write_proposal(&root, "p-stale", "2026-08-29T03:30:00Z", &["was live"], 7);

        let out = check_proposal_review(&root, &root.join("no-sessions"), now());
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].summary.contains("can no longer be applied"));
        assert!(out[0].detail.contains("p-stale"));
        // Supersede, never reject: rejecting marks the reflections processed
        // and loses corrections the owner never ruled on.
        let argv = &out[0].remedy.as_ref().unwrap().argv;
        assert!(argv.contains(&"supersede".to_string()), "{argv:?}");
        assert!(!argv.contains(&"reject".to_string()), "{argv:?}");
    }

    /// `accept`'s other refusal: a proposal whose baseline still matches but
    /// which rests on a session the owner marked as an experiment can never
    /// apply, so it is paper too, freed by the same verb — never reported as
    /// a review awaiting the owner (review of #382).
    #[test]
    fn a_proposal_resting_on_a_marked_session_is_unappliable() {
        let root = store_at("marked");
        write_proposal(&root, "p-marked", "2026-08-29T03:30:00Z", &[], 2);
        std::fs::write(
            root.join("reflections.jsonl"),
            serde_json::json!({
                "id": "r-0", "domain": "behavior", "session_id": "s-probe",
                "trigger": "steer", "context": "c", "intervention": "i",
                "reflexion_text": "t", "error_type": null, "confidence": null,
                "created_at": "2026-08-28T00:00:00Z", "origin": "clean"
            })
            .to_string()
                + "\n",
        )
        .unwrap();
        let sessions = root.join("sessions");
        // Unmarked, it is an ordinary, fresh proposal: nothing to say.
        assert!(check_proposal_review(&root, &sessions, now()).is_empty());
        crate::session::Marks::append(
            &sessions,
            &crate::session::Mark {
                session_id: "s-probe".into(),
                action: crate::session::MarkAction::Experiment,
                at: Utc::now(),
                reason: None,
            },
        )
        .unwrap();
        let out = check_proposal_review(&root, &sessions, now());
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].summary.contains("can no longer be applied"));
        assert!(out[0].detail.contains("p-marked"));
        let argv = &out[0].remedy.as_ref().unwrap().argv;
        assert!(argv.contains(&"supersede".to_string()), "{argv:?}");
    }

    /// No proposals directory is a young install, not a fault.
    #[test]
    fn a_store_that_has_never_staged_one_is_silent() {
        let dir = std::env::temp_dir().join("mecha-doctor-proposals-absent");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(check_proposal_review(&dir, &dir.join("no-sessions"), now()).is_empty());
    }

    #[test]
    fn a_window_dominated_by_smoke_tests_is_a_finding_not_a_healthy_store() {
        use crate::session::{Record, RunStats, Session, SessionKind, SessionMeta};
        let dir = std::env::temp_dir().join(format!("doctor-hidden-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mk = |id: &str, kind: SessionKind, stamp: &str| {
            let s = Session::create(
                &dir,
                SessionMeta {
                    id: id.into(),
                    created_at: chrono::DateTime::parse_from_rfc3339(stamp)
                        .unwrap()
                        .with_timezone(&chrono::Utc),
                    provider: "local".into(),
                    model: "m".into(),
                    workspace: std::path::PathBuf::from("/tmp"),
                    title: None,
                    kind: Some(kind),
                },
            )
            .unwrap();
            s.append(&Record::Outcome(RunStats::default())).unwrap();
        };
        mk(
            "20260801T000003-web",
            SessionKind::Web,
            "2026-08-01T00:00:03Z",
        );
        mk(
            "20260801T000002-t1",
            SessionKind::Test,
            "2026-08-01T00:00:02Z",
        );
        mk(
            "20260801T000001-t2",
            SessionKind::Test,
            "2026-08-01T00:00:01Z",
        );
        let findings = check_runs(&dir, None);
        assert!(
            findings
                .iter()
                .any(|f| f.summary.contains("2 smoke-test session(s) it hid")),
            "{findings:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
