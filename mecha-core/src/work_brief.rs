//! One work item per (account, thread). The only mutation door is
//! the store, which validates each act before saving.
//! The graph receives only observations, never the brief or the mail key.
//!
//! A blank with source `owner` needs a value only the owner can supply.
//! The row will show its source as “you”.
//! Work may start with that blank still open.
//!
//! A blank is `{{name}}`. All displayed lengths count Unicode scalar values.
//! Names, account labels and MIME types have room for 128, subjects 256,
//! thread and completion pointers 512, file paths 1,024, request bodies
//! 8,000 and previews 16,000. A carried name is the original tamed name
//! (120 ASCII characters). Addresses use the mail rule parser (254 bytes).
//! Local IDs, tool names and blank names are ASCII tokens up to 64 bytes,
//! the length the graph's log takes.
//!
//! One brief holds up to 32 recipients, 32 blanks, 12 steps of 400 characters
//! and 12 requests, each subject to the carried file count and byte limits.
//! The store caps the whole item at 2 MiB, including both snapshots, 128
//! runs, drafts and asks each, 12 outreach threads and 264 pending events.
//! Refuse an overflow rather than evict a pin, association or observation.
//!
//! Calls made before a task is bound queue locally. Old graphs never receive
//! an event call. Old clients see the same tool schema and make ordinary
//! edits on either graph. Retry uses the original event id and occurrence
//! time, including when the first acknowledgement was lost.

use crate::{capture::Shape, carried, grounding, mail_rules::engine::parsed_address};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod completion;
pub use completion::{Report, REPORT_FILE};
pub mod execution;
pub mod planning;
mod store;
pub use store::{Act, Store, Ticket};
#[cfg(test)]
mod tests;

// Closed words are strict on write and inert on an older reader.
macro_rules! words {
    ($name:ident { $($word:ident),+ }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($word,)+ #[serde(other)] Unknown }
    };
}
words!(Offer {
    Manual,
    Made,
    Shown,
    Taken,
    Declined,
    Expired
});
words!(Status {
    Offered,
    Planning,
    Proposed,
    Approved,
    Started,
    Dropped
});
words!(Deliverable {
    Reply,
    NewMessage,
    Report,
    Decision
});
words!(By { Mecha, Owner, Wait });
words!(DoneKind {
    ReplySent,
    MessageSent,
    ReportSaved,
    DecisionRecorded
});
words!(Field {
    Deliverable,
    GoesTo,
    Preview,
    Steps,
    PeopleToAsk,
    DoneWhen
});
words!(EventKind {
    OfferMade,
    OfferShown,
    OfferTaken,
    OfferDeclined,
    OfferExpired,
    BriefProposed,
    BriefApproved,
    AskRaised,
    AskAnswered
});

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thread {
    pub account: String,
    pub thread_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    pub address: String,
    pub display_name: Option<String>,
}

impl Address {
    fn key(&self, field: &str) -> Result<String> {
        if let Some(name) = &self.display_name {
            shown(&format!("{field}.display_name"), name, 128)?;
        }
        parsed_address(&self.address)
            .with_context(|| format!("Give {field}.address one bare address of at most 254 bytes, with the display name separate."))
    }

    pub fn matches(&self, other: &str) -> bool {
        parsed_address(&self.address)
            .is_some_and(|key| parsed_address(other).as_ref() == Some(&key))
    }
}

// Names are labels only. In particular they can neither hide a recipient
// edit nor make a second request to the same mailbox a new request.
impl PartialEq for Address {
    fn eq(&self, other: &Self) -> bool {
        self.address.eq_ignore_ascii_case(&other.address)
    }
}
impl Eq for Address {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoesTo {
    pub addresses: Vec<Address>,
    pub subject: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    /// The request row is known before the provider assigns its thread.
    Outreach { request_id: String },
    /// Only a recorded owner write can supply the value.
    Owner,
    /// A future call by one of this item's runs, identified at fill time.
    Read { tool: String },
    /// A specific call in the planning conversation.
    Tool { session_id: String, call_id: String },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blank {
    pub name: String,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub text: String,
    pub blanks: Vec<Blank>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub text: String,
    pub by: By,
}

/// Metadata only. Never open this path. Bytes belong to carried::pin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub mime_type: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: String,
    pub to: Address,
    pub subject: String,
    pub body: String,
    pub attachments: Vec<Pin>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoneWhen {
    pub kind: DoneKind,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    pub deliverable: Deliverable,
    pub goes_to: Option<GoesTo>,
    pub preview: Preview,
    pub steps: Vec<Step>,
    pub people_to_ask: Vec<Request>,
    pub done_when: DoneWhen,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub session_id: String,
    pub run_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    // First on disk so a mail listing can skip unstarted plans with a
    // short prefix read. Older orderings fall back to a validated read.
    pub runs: Vec<Run>,
    pub item_id: String,
    pub thread: Thread,
    pub shape: Shape,
    pub offer: Offer,
    pub status: Status,
    pub planning_session: Option<String>,
    pub proposed: Option<Brief>,
    /// The model's proposal stays intact for comparison at agreement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    edited: Option<Brief>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    protected: Vec<Field>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<Field>,
    pub approved: Option<Brief>,
    pub changed_fields: Vec<Field>,
    /// How many times the planning conversation replaced its proposal.
    #[serde(default)]
    pub revisions: u32,
    // No wire value, not even false or a partial taint, can clear a leg.
    #[serde(default = "crate::agent::unknown_taint", deserialize_with = "armed")]
    armed: crate::agent::Taint,
    pub task_id: Option<String>,
    #[serde(default)]
    pub stopped: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    fills: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    located: BTreeSet<String>,
    // Hash of a completed read, including its input, result and run.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    reads: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    answers: BTreeMap<String, String>,
    /// Only an owner decision can leave these outreach blanks for review.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    without: BTreeSet<String>,
    /// Request id to the provider's account-scoped thread.
    pub outreach: BTreeMap<String, Thread>,
    pub drafts: Vec<String>,
    pub deliverable_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_question: Option<String>,
    /// Ask id to whether it has been answered. Kept for replay safety.
    asks: BTreeMap<String, bool>,
    pending: Vec<Event>,
    warned: bool,
}

fn armed<'de, D: serde::Deserializer<'de>>(d: D) -> Result<crate::agent::Taint, D::Error> {
    serde::de::IgnoredAny::deserialize(d)?;
    Ok(crate::agent::unknown_taint())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    event_id: String,
    item_id: String,
    at: chrono::DateTime<chrono::Utc>,
    kind: EventKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    shape: Option<Shape>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_fields: Option<Vec<Field>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ask_id: Option<String>,
}

/// Mail as it will read: paragraphs, so line breaks and tabs are its own.
/// Everything else [`shown`] refuses is refused line by line.
fn prose(field: &str, text: &str, max: usize) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.chars().count() <= max,
        "Give {field} 1 to {max} nonblank characters."
    );
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        shown(field, &line.replace('\t', " "), max)?;
    }
    Ok(())
}

fn shown(field: &str, text: &str, max: usize) -> Result<()> {
    static UNSAFE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]").unwrap());
    ensure!(text.len() <= max*4 && !text.trim().is_empty() && text.chars().count() <= max && !UNSAFE.is_match(text) && !text.chars().any(crate::title::is_format_char),
        "Give {field} 1 to {max} nonblank characters without controls, line breaks or format characters.");
    Ok(())
}

fn id(field: &str, value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 64
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "Give {field} 1 to 64 ASCII letters, digits, '-' or '_'."
    );
    Ok(())
}

impl Thread {
    fn validate(&self) -> Result<()> {
        shown("account", &self.account, 128)?;
        shown("thread_id", &self.thread_id, 512)
    }
}

impl Brief {
    fn editable(&self) -> Result<()> {
        ensure!(
            !self
                .preview
                .blanks
                .iter()
                .any(|b| matches!(b.source, Source::Tool { .. })),
            "Use owner, read or outreach for preview.blanks.source."
        );
        Ok(())
    }

    fn changed(&self, other: &Self) -> Vec<Field> {
        [
            (self.deliverable != other.deliverable, Field::Deliverable),
            (self.goes_to != other.goes_to, Field::GoesTo),
            (self.preview != other.preview, Field::Preview),
            (self.steps != other.steps, Field::Steps),
            (
                self.people_to_ask != other.people_to_ask,
                Field::PeopleToAsk,
            ),
            (self.done_when != other.done_when, Field::DoneWhen),
        ]
        .into_iter()
        .filter_map(|(diff, field)| diff.then_some(field))
        .collect()
    }

    fn validate(&self, thread: &Thread) -> Result<()> {
        use Deliverable::*;
        let expected = match self.deliverable {
            Reply => DoneKind::ReplySent,
            NewMessage => DoneKind::MessageSent,
            Report => DoneKind::ReportSaved,
            Decision => DoneKind::DecisionRecorded,
            Unknown => bail!("Choose reply, new_message, report or decision."),
        };
        ensure!(
            self.done_when.kind == expected,
            "Set done_when.kind to {} for this deliverable.",
            serde_json::to_value(expected)?
        );
        shown("done_when.id", &self.done_when.id, 512)?;
        ensure!(
            !self.done_when.id.contains(char::is_whitespace),
            "Give one id without spaces for done_when."
        );
        ensure!(
            self.deliverable != Reply || self.done_when.id == thread.thread_id,
            "Point reply_sent at this thread."
        );
        ensure!(
            self.goes_to.is_some() == matches!(self.deliverable, Reply | NewMessage),
            "Give goes_to only and always for reply or new_message."
        );
        if let Some(to) = &self.goes_to {
            ensure!(
                (1..=32).contains(&to.addresses.len()),
                "Give goes_to.addresses 1 to 32 recipients."
            );
            let mut seen = BTreeSet::new();
            for (i, recipient) in to.addresses.iter().enumerate() {
                ensure!(
                    seen.insert(recipient.key(&format!("goes_to.addresses[{i}]"))?),
                    "List each recipient once."
                );
            }
            ensure!(
                to.subject.is_some() == (self.deliverable == NewMessage),
                "Give a subject only and always for new_message."
            );
            if let Some(s) = &to.subject {
                shown("goes_to.subject", s, 256)?;
            }
        }
        ensure!((1..=12).contains(&self.steps.len()), "Give 1 to 12 steps.");
        for (i, step) in self.steps.iter().enumerate() {
            shown(&format!("steps[{i}].text"), &step.text, 400)?;
            ensure!(step.by != By::Unknown, "Set by to mecha, owner or wait.");
        }
        ensure!(
            self.people_to_ask.len() <= 12,
            "List at most 12 people in people_to_ask."
        );
        let mut people = BTreeSet::new();
        let mut requests = BTreeSet::new();
        for (i, request) in self.people_to_ask.iter().enumerate() {
            let row = format!("people_to_ask[{i}]");
            id(&format!("{row}.id"), &request.id)?;
            ensure!(
                requests.insert(&request.id),
                "Give each request its own id."
            );
            ensure!(
                people.insert(request.to.key(&format!("{row}.to"))?),
                "Ask each address once."
            );
            shown(&format!("{row}.subject"), &request.subject, 256)?;
            prose(&format!("{row}.body"), &request.body, 8000)?;
            ensure!(
                request.attachments.len() <= carried::MAX_FILES,
                "Keep {row}.attachments to at most {} files.",
                carried::MAX_FILES
            );
            let mut total = 0u64;
            let mut names = BTreeSet::new();
            for (j, pin) in request.attachments.iter().enumerate() {
                let file = format!("{row}.attachments[{j}]");
                shown(&format!("{file}.path"), &pin.path, 1024)?;
                shown(&format!("{file}.name"), &pin.name, 120)?;
                shown(&format!("{file}.mime_type"), &pin.mime_type, 128)?;
                ensure!(
                    names.insert(pin.name.to_ascii_lowercase()),
                    "Give carried files distinct names."
                );
                ensure!(
                    carried::is_sha256(&pin.sha256),
                    "Give {file}.sha256 exactly 64 lowercase hexadecimal digits."
                );
                ensure!(
                    pin.name == crate::workspace_files::tame_filename(&pin.path, "attachment")
                        && pin.mime_type == carried::mime_of(&pin.name),
                    "Use the original carried file name and MIME type for {file}."
                );
                total = total.saturating_add(pin.size);
                ensure!(
                    total <= carried::MAX_BYTES,
                    "Keep {row}.attachments to at most {} bytes total.",
                    carried::MAX_BYTES
                );
            }
        }
        prose("preview.text", &self.preview.text, 16000)?;
        ensure!(
            self.preview.blanks.len() <= 32,
            "Use at most 32 blanks in preview.blanks."
        );
        let mut names = BTreeSet::new();
        for (i, blank) in self.preview.blanks.iter().enumerate() {
            let field = format!("preview.blanks[{i}]");
            id(&format!("{field}.name"), &blank.name)?;
            ensure!(
                names.insert(blank.name.as_str()),
                "Give each blank a unique name."
            );
            match &blank.source {
                Source::Owner => (),
                Source::Read { tool } => id(&format!("{field}.source.tool"), tool)?,
                Source::Outreach { request_id } => {
                    id(&format!("{field}.source.request_id"), request_id)?;
                    ensure!(
                        requests.contains(request_id),
                        "Name a request in people_to_ask as the outreach source."
                    );
                }
                Source::Tool {
                    session_id,
                    call_id,
                } => {
                    id(&format!("{field}.source.session_id"), session_id)?;
                    id(&format!("{field}.source.call_id"), call_id)?;
                }
                Source::Unknown => {
                    bail!("Choose owner, read, outreach or tool for {field}.source.")
                }
            }
        }
        let mut used = BTreeSet::new();
        // A subject goes out too, so its blanks are declared as the text's are.
        let subject = self.goes_to.as_ref().and_then(|g| g.subject.as_deref());
        let text = [subject.unwrap_or(""), &self.preview.text].join("\n");
        let mut tail = text.as_str();
        while let Some((before, rest)) = tail.split_once("{{") {
            let (name, after) = rest
                .split_once("}}")
                .context("Close each {{name}} in the preview.")?;
            ensure!(
                !before.contains("}}") && names.contains(name),
                "Declare every {{{{name}}}} in the preview and its subject."
            );
            used.insert(name);
            tail = after;
        }
        ensure!(
            !tail.contains("}}") && names == used,
            "Use each declared blank in the preview as {{{{name}}}}."
        );
        Ok(())
    }
}

/// A candidate value and its citation. A Read blank must cite a concrete
/// Tool call. Naming Owner here is a claim, never evidence of authorship.
pub struct Fill<'a> {
    pub source: &'a Source,
    pub text: &'a str,
}

/// Supplied by the harness for this item and blank. Never deserialize this
/// from a proposal or a fill. Owner values are just what the owner wrote
/// into this blank, never a whole approved preview or a model's draft.
#[derive(Clone, Copy)]
pub enum Recorded<'a> {
    OwnerPreviewBeforeStart {
        value: &'a str,
    },
    OwnerAnswer {
        ask_id: &'a str,
        value: &'a str,
    },
    OwnerDraftEdit {
        draft_id: &'a str,
        value: &'a str,
    },
    /// A successful result for the cited session and call (or outreach
    /// request). The run id and resolved effect come from the record.
    Call {
        tool: &'a str,
        text: &'a str,
        holds_own_thread: bool,
        run_id: Option<&'a str>,
        effect: crate::tool::effect::EffectClass,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Check {
    Filled,
    Blank,
    Elsewhere(Reason),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reason {
    WrongSource,
    MissingRecord,
    UnconfirmedOwner,
    WrongRun,
    WrongTool,
    NotRead,
    OwnThread,
    Stale,
    ValueNotFound,
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use Reason::*;
        f.write_str(match self {
            OwnThread => "That result also holds the sender's own mail. Open the other thread and use that call.",
            WrongSource | UnconfirmedOwner => "Use the source named in the brief. Leave owner blanks for the owner.",
            MissingRecord | WrongRun => "Read the source again in this job and use that call.",
            WrongTool => "Read from the same source as the planned lookup and use that call.",
            NotRead => "Use a successful read of the planned source.",
            Stale => "This result was replaced. Read the source again.",
            ValueNotFound => "Copy the exact value from the recorded result or leave the blank empty.",
        })
    }
}

// Keep custom lookup names exact. A namespace alone never makes two
// unknown tools interchangeable. The effect is checked independently.
fn read_family(tool: &str) -> Option<&'static str> {
    Some(match tool.rsplit("__").next()? {
        "mail_search" | "mail_recent" | "mail_get_thread" | "mail_attachment_get" => "mail",
        "calendar_list" | "calendar_list_events" | "calendar_freebusy" => "calendar",
        "docs_list" | "docs_read" | "sheets_read" | "slides_read" => "documents",
        "kg_search" | "kg_entity" | "kg_related" | "kg_timeline" | "kg_notes" | "kg_verify"
        | "kg_pending" | "kg_shadow_queue" | "kg_task_list" => "graph",
        "fs_read" | "fs_list" | "fs_search" | "document_read" => "files",
        "web_search" | "web_open" | "http_fetch" => "web",
        _ => return None,
    })
}

impl Item {
    /// Compare the exact wire form, including address spelling and labels.
    pub fn version(&self) -> String {
        use sha2::{Digest, Sha256};
        let bytes = serde_json::to_vec(&(
            &self.item_id,
            &self.planning_session,
            self.status,
            self.revisions,
            self.runs.last(),
            self.brief(),
        ))
        .expect("brief fields serialize");
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    pub fn ended(&self) -> bool {
        self.status == Status::Dropped || self.deliverable_id.is_some()
    }

    pub fn taint(&self) -> crate::agent::Taint {
        self.armed
    }
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn brief(&self) -> Option<&Brief> {
        self.approved
            .as_ref()
            .or(self.edited.as_ref())
            .or(self.proposed.as_ref())
    }

    /// Look up the citation independently for the named blank. The lookup
    /// must return None for an ambiguous call or unknown thread provenance.
    pub fn check_blanks<'a>(
        &self,
        fills: &BTreeMap<String, Fill<'_>>,
        lookup: impl Fn(&str, &Source) -> Option<Recorded<'a>>,
    ) -> Result<BTreeMap<&str, Check>> {
        ensure!(!self.unknown(), "Cannot ground an unrecognized work item.");
        let mut checks = BTreeMap::new();
        if let Some(brief) = self.brief() {
            brief.validate(&self.thread)?;
            for blank in &brief.preview.blanks {
                let check = match fills.get(&blank.name) {
                    None => Check::Blank,
                    Some(fill) if fill.text.trim().is_empty() => Check::Blank,
                    Some(fill) => match self.verify_fill(blank, fill, &lookup) {
                        Ok(()) => Check::Filled,
                        Err(reason) => Check::Elsewhere(reason),
                    },
                };
                checks.insert(blank.name.as_str(), check);
            }
        }
        Ok(checks)
    }

    fn verify_fill<'a>(
        &self,
        blank: &Blank,
        fill: &Fill<'_>,
        lookup: &impl Fn(&str, &Source) -> Option<Recorded<'a>>,
    ) -> std::result::Result<(), Reason> {
        use crate::tool::effect::EffectClass;
        use Reason::*;

        match (&blank.source, fill.source) {
            (
                Source::Read { .. },
                Source::Tool {
                    session_id,
                    call_id,
                },
            ) => {
                if !self.runs.iter().any(|r| r.session_id == *session_id) {
                    return Err(WrongRun);
                }
                if id("call id", call_id).is_err() {
                    return Err(WrongSource);
                }
            }
            (Source::Read { .. }, _) => return Err(WrongSource),
            (expected, cited) if expected != cited => return Err(WrongSource),
            (Source::Tool { session_id, .. }, _)
                if self.planning_session.as_ref() != Some(session_id) =>
            {
                return Err(WrongSource)
            }
            _ => (),
        }
        let recorded = lookup(&blank.name, fill.source).ok_or(MissingRecord)?;
        if blank.source == Source::Owner {
            let written = match recorded {
                Recorded::OwnerPreviewBeforeStart { value } => value,
                Recorded::OwnerAnswer { ask_id, value } if self.asks.get(ask_id) == Some(&true) => {
                    value
                }
                Recorded::OwnerDraftEdit { draft_id, value }
                    if self.drafts.iter().any(|d| d == draft_id) =>
                {
                    value
                }
                _ => return Err(UnconfirmedOwner),
            };
            return if written == fill.text {
                Ok(())
            } else {
                Err(ValueNotFound)
            };
        }
        let Recorded::Call {
            tool,
            text,
            holds_own_thread,
            run_id,
            effect,
        } = recorded
        else {
            return Err(WrongSource);
        };
        if holds_own_thread {
            return Err(OwnThread);
        }
        if let (Source::Read { tool: expected }, Source::Tool { session_id, .. }) =
            (&blank.source, fill.source)
        {
            // A session may host more than one run. Match the pair.
            if !self
                .runs
                .iter()
                .any(|r| &r.session_id == session_id && Some(r.run_id.as_str()) == run_id)
            {
                return Err(WrongRun);
            }
            if tool != expected
                && !read_family(expected).is_some_and(|family| read_family(tool) == Some(family))
            {
                return Err(WrongTool);
            }
            if !matches!(effect, EffectClass::Read | EffectClass::ReadThatRecords) {
                return Err(NotRead);
            }
        }
        if text.starts_with(crate::compact::SUPERSEDED_MARKER) {
            return Err(Stale);
        }
        if !text.contains(fill.text) || !grounding::holds(text, fill.text) {
            return Err(ValueNotFound);
        }
        Ok(())
    }

    /// A blank still showing, however a draft came to spell it: spaces inside
    /// the braces and letter case do not fill one.
    pub fn visible_blank(&self, text: &str) -> Option<&str> {
        let shown: Vec<&str> = text
            .split("{{")
            .skip(1)
            .filter_map(|rest| Some(rest.split_once("}}")?.0.trim()))
            .collect();
        self.brief()?
            .preview
            .blanks
            .iter()
            .find(|b| shown.iter().any(|s| s.eq_ignore_ascii_case(&b.name)))
            .map(|b| b.name.as_str())
    }
}
