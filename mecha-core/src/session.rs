//! Session transcripts.
//!
//! One JSONL file per run: a header line describing the session, then one line
//! per message. Append-only, so a crashed run still leaves a readable
//! transcript, and `mecha sessions resume` can pick it back up.

pub mod call;

use crate::agent::{Agent, Conversation, Taint};
use crate::config::{Config, PermissionMode, TrifectaPolicy};
use crate::message::{Effort, Message, Usage};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The raw conversation needs the bearer key to resume. Search, displays
/// and exports must never pass it to another conversation. Match the token
/// itself so this also covers quoted results, JSON arguments and rewrites.
pub fn redact_edit_keys(text: &str) -> std::borrow::Cow<'_, str> {
    static KEY: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"mecha_edit_[0-9a-f]{32}").unwrap());
    KEY.replace_all(text, "[private key hidden]")
}

/// Retain a fully decoded discriminator when later payload parsing fails.
/// A torn discriminator itself is not recognized. No raw substring can
/// mistake quoted content for authority or miss JSON Unicode escapes.
fn malformed_dynamic_record(line: &str) -> bool {
    use serde::de::{IgnoredAny, MapAccess, Visitor};
    struct Scan<'a>(&'a mut bool);
    impl<'de> Visitor<'de> for Scan<'_> {
        type Value = ();
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a transcript record object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
            while let Some(key) = map.next_key::<String>()? {
                if key == "record" {
                    let tag = map.next_value::<serde_json::Value>()?;
                    *self.0 |= matches!(
                        tag.as_str(),
                        Some("goal_context_decision" | "goal_context_clear" | "chat_memory")
                    );
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(())
        }
    }
    let mut found = false;
    let mut deserializer = serde_json::Deserializer::from_str(line);
    let _ = serde::Deserializer::deserialize_map(&mut deserializer, Scan(&mut found));
    found
}

/// The index and new blocks when `after` differs from `before` only by
/// blocks appended to the end of `before`'s last message (and possibly
/// messages after it) — the shape of the loop's folds into the turn a door
/// already recorded. Every other field of the message must be equal, so a
/// fold never smuggles a changed role, provenance or plan past the record.
fn extension_of(
    before: &[Message],
    after: &[Message],
) -> Option<(usize, Vec<crate::message::Block>)> {
    let index = before.len().checked_sub(1)?;
    if after.len() < before.len() || after[..index] != before[..index] {
        return None;
    }
    let (was, is) = (&before[index], &after[index]);
    let bare = |m: &Message| Message {
        content: Vec::new(),
        ..m.clone()
    };
    let kept = was.content.len();
    (bare(was) == bare(is) && is.content.len() > kept && is.content[..kept] == was.content[..])
        .then(|| (index, is.content[kept..].to_vec()))
}

/// Canonical native bytes, including the single record terminator.
pub(crate) fn encode_record_line(record: &Record) -> Result<Vec<u8>> {
    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    Ok(line)
}

/// Construct the outcome once, including its recording timestamp.
pub(crate) fn outcome_record(outcome: &crate::agent::RunOutcome) -> Record {
    let mut row = RunStats::from(outcome);
    row.ended_at = Some(Utc::now());
    Record::Outcome(row)
}

/// Shared native run order. The sink owns append durability and the proof that
/// an Extend still addresses the exact currently recorded logical history.
/// Legacy program/blob persistence remains with Session::record_run.
pub(crate) fn record_run_messages_and_metadata<S>(
    sink: &mut S,
    session_id: &str,
    before: &[Message],
    convo: &Conversation,
    mut append: impl FnMut(&mut S, &Record) -> Result<()>,
    mut prove_before: impl FnMut(&mut S, &[Message]) -> Result<bool>,
) -> Result<()> {
    let mut prev: &[Message] = before;
    for state in &convo.rewritten {
        record_transition(sink, prev, state, &mut append, &mut prove_before)?;
        prev = state;
    }
    record_transition(sink, prev, &convo.messages, &mut append, &mut prove_before)?;
    // Once after the whole transition walk, never per snapshot. A rollback
    // can remove a message, but cannot undo what already ran.
    for call in convo.calls.iter() {
        let record = Record::Call {
            session_id: session_id.to_owned(),
            call: call.clone(),
        };
        // A failed optional append must not suppress the host's taint
        // checkpoint or outcome. Never retry a possibly partial write.
        if let Err(error) = append(sink, &record) {
            tracing::warn!(%error, run = %call.run_id, batch = call.batch,
                ordinal = call.ordinal, "could not append call record");
        }
    }
    for repeat in convo.calls.repeats(session_id) {
        if let Err(error) = append(sink, &repeat) {
            tracing::warn!(%error, "could not append repeat record");
        }
    }
    // The harness's notes the run sent — the calendar reference
    // (`Agent::now_notes`), which is no longer in the messages: what the
    // run read, kept beside what it said. After the messages, which
    // `Session::read` allows: a notes line pushes no taint checkpoint.
    if !convo.harness_notes.is_empty() {
        append(
            sink,
            &Record::Notes {
                notes: convo.harness_notes.clone(),
            },
        )?;
    }
    // Unconditionally, like the anchor below: an empty set is how a
    // `/clear` reaches the file.
    append(
        sink,
        &Record::Grants {
            grants: convo.grants.clone(),
        },
    )?;
    append(
        sink,
        &Record::GoalAnchor {
            goal: convo.goal_anchor.clone(),
        },
    )?;
    Ok(())
}

/// One before→after step. When the run only appended, the new tail is
/// appended here too. When it rewrote what was already recorded —
/// compaction, eviction, thinning, all of which edit earlier messages in
/// place — a [`Record::Rewrite`] carries the whole current list instead,
/// because slicing a rewritten transcript records a lie: the old head
/// stays in the file, the rebuilt one (summary included) never lands.
///
/// Comparison, not a flag from the loop: any mutation the loop grows
/// later is caught by construction, and the clone this costs is one more
/// beside the one the loop already pays per request.
///
/// **A fold into the last recorded message is an extension, not a
/// rewrite** (3a-3): when everything but that message is unchanged and it
/// only gained blocks at its end — the calendar reference or the
/// situation brief folded into the owner's turn the door already wrote —
/// a [`Record::Extend`] carries those blocks, followed by the new tail.
/// Anything else that touched recorded messages is still a rewrite.
///
/// **An extension is written only when the file provably ends on
/// `before`** (review of #316). A rewrite carries the whole list, so it
/// repaired a caller whose `before` was not what the file held; an
/// extension carries an index, and against a file that does not end
/// where `before` does it would be skipped on load and the head lost —
/// which is what the Slack door, whose per-run session held none of the
/// thread, would have recorded. So the file is read back first (once per
/// fold, which is rare) and anything short of `before` exactly falls
/// back to the rewrite.
fn record_transition<S>(
    sink: &mut S,
    before: &[Message],
    after: &[Message],
    append: &mut impl FnMut(&mut S, &Record) -> Result<()>,
    prove_before: &mut impl FnMut(&mut S, &[Message]) -> Result<bool>,
) -> Result<()> {
    let appended_only = after.len() >= before.len() && after[..before.len()] == *before;
    if !appended_only {
        if let Some((index, blocks)) = extension_of(before, after) {
            if prove_before(sink, before)? {
                append(sink, &Record::Extend { index, blocks })?;
            } else {
                return append(
                    sink,
                    &Record::Rewrite {
                        messages: after.to_vec(),
                    },
                );
            }
        } else {
            return append(
                sink,
                &Record::Rewrite {
                    messages: after.to_vec(),
                },
            );
        }
    }
    for message in &after[before.len()..] {
        append(sink, &Record::Message(message.clone()))?;
    }
    Ok(())
}

/// A `message` record whose blocks a newer build wrote, read as far as this
/// build can.
///
/// `Block` is a closed enum written to an append-only store — a wire format
/// — and `serde` fails the whole record on a variant it does not know. Read
/// strictly, a message carrying one new block kind was *dropped from the
/// resumed conversation*, which can orphan a `tool_result` and 400 every
/// later request on the session. So a line that failed the strict parse is
/// retried block by block: the blocks this build knows are kept, the rest
/// are counted and logged, and the message survives with what it has. A
/// message left with no blocks at all, or a role this build does not know,
/// is still dropped — there is nothing left to keep.
///
/// The residue, stated: if a future build adds a block kind that *produces*
/// a result — a second `tool_use` shape — dropping it leaves the answering
/// `tool_result` orphaned in the next message, and nothing prunes orphans
/// at load. Strictly better than dropping the whole message either way,
/// and the fix when that day comes is a load-time orphan sweep beside this.
pub(crate) fn lenient_record(line: &str) -> Option<Record> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    match v.get("record").and_then(serde_json::Value::as_str)? {
        "message" => lenient_message(&v).map(Record::Message),
        // A rewrite carries a whole message list, and is the record where
        // dropping the line costs a compaction: the resumed conversation would
        // be the pre-compaction one, oversized, with the summary lost.
        "rewrite" => {
            let kept: Vec<Message> = v
                .get("messages")?
                .as_array()?
                .iter()
                .filter_map(lenient_message)
                .collect();
            (!kept.is_empty()).then_some(Record::Rewrite { messages: kept })
        }
        // An extension is harness text folded into a recorded message; a
        // block this build cannot read costs that block, as in a message.
        "extend" => {
            let index = usize::try_from(v.get("index")?.as_u64()?).ok()?;
            let blocks: Vec<crate::message::Block> = v
                .get("blocks")?
                .as_array()?
                .iter()
                .filter_map(|b| serde_json::from_value(b.clone()).ok())
                .collect();
            (!blocks.is_empty()).then_some(Record::Extend { index, blocks })
        }
        _ => None,
    }
}

/// One message object — `{"role": …, "content": [...]}` — read as far as
/// this build can. See [`lenient_record`].
fn lenient_message(v: &serde_json::Value) -> Option<Message> {
    let role: crate::message::Role = serde_json::from_value(v.get("role")?.clone()).ok()?;
    let raw = v.get("content")?.as_array()?;
    let mut content = Vec::with_capacity(raw.len());
    let mut dropped = 0usize;
    for block in raw {
        match serde_json::from_value::<crate::message::Block>(block.clone()) {
            Ok(b) => content.push(b),
            Err(_) => dropped += 1,
        }
    }
    if content.is_empty() {
        return None;
    }
    if dropped > 0 {
        tracing::warn!(
            dropped,
            kept = content.len(),
            "a transcript message carried blocks this build cannot read; kept the rest"
        );
    }
    Some(Message {
        plan_results: Vec::new(),
        harness: v.get("harness").and_then(|v| v.as_bool()).unwrap_or(false),
        planning: v
            .get("planning")
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        tool_provenance: v
            .get("tool_provenance")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default(),
        role,
        content,
    })
}

/// Read a `stop_cause` that may have been written by a newer build.
///
/// Same rule as [`lenient_message`]: `StopCause` is a wire format, and a
/// variant this build does not know degrades to `None` rather than failing
/// the `Outcome` record — which would erase the run from the corpus on load.
pub(crate) fn lenient_stop_cause<'de, D>(
    d: D,
) -> std::result::Result<Option<crate::agent::StopCause>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()))
}

/// `RunConfig::levers_off`'s loader. The field is a list of a closed enum on
/// an append-only store, so it is a wire format like `StopCause` — but the
/// degradation is the whole list, never one entry of it. A lever this build
/// does not know, dropped from `levers_off`, would read as *on*: a record
/// that said "the appraiser's pass was absent" would say nothing at all. So
/// one unknown name makes the recorded set `None` — unknown, the same
/// answer a session from before the field existed gives — and a reader
/// that partitions runs by lever puts it with those, not with "all on".
fn lenient_levers<'de, D>(d: D) -> std::result::Result<Option<Vec<crate::harness::Lever>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let names = Option::<Vec<String>>::deserialize(d)?;
    Ok(names.and_then(|names| {
        names
            .iter()
            .map(|n| crate::harness::Lever::parse(n))
            .collect::<Option<Vec<_>>>()
    }))
}

/// `RunConfig::features_on`'s loader, on [`lenient_levers`]' wire rule: the
/// whole set degrades, never one entry. A feature this build does not know,
/// dropped from the set, would read as *off*, and two arms that differed in
/// it would read as identical — so one unknown id makes the set `None`,
/// unknown, filed with the sessions recorded before the field existed
/// (FEATURES-DESIGN.md §5.1).
fn lenient_features<'de, D>(
    d: D,
) -> std::result::Result<Option<Vec<crate::feature::Feature>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let ids = Option::<Vec<String>>::deserialize(d)?;
    Ok(ids.and_then(|ids| {
        ids.iter()
            .map(|id| crate::feature::Feature::parse(id))
            .collect::<Option<Vec<_>>>()
    }))
}

/// Feature-independent marker: only an authenticated memory attachment may resume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMemoryMarker {
    pub protocol: String,
    pub conversation_id: String,
    pub authority: String,
    pub attachment: String,
}
impl ChatMemoryMarker {
    fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            matches!(
                self.protocol.as_str(),
                "ordinary-chat-memory-v1"
                    | "ordinary-chat-memory-v2"
                    | "ordinary-chat-memory-v3"
                    | "ordinary-chat-memory-v4"
                    | "ordinary-chat-memory-v5"
                    | "ordinary-chat-task-start-v1"
            ) && !self.conversation_id.is_empty()
                && self.conversation_id.len() <= 256
                && !self.authority.is_empty()
                && self.authority.len() <= 256
                && self.attachment.len() == 64
                && self
                    .attachment
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "invalid chat memory attachment marker"
        );
        Ok(())
    }
}

/// One complete block of recalled context, kept out of observations.
#[cfg(feature = "memory-prototype")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recalled {
    pub text: String,
    pub external: bool,
}

// The two run-describing rows, `Outcome(RunStats)` and `Config(RunConfig)`,
// are each a few hundred bytes larger than a message, and they trade places
// as the largest whenever either grows a field: boxing one makes the other
// the outlier. A transcript is read one record at a time and the rare
// collected `Vec<Record>` is short, so the size is accepted rather than every
// construction site boxed (tripped when `ended_at` and `program_read_bytes`
// landed together).
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum Record {
    Meta(SessionMeta),
    ChatMemory {
        marker: ChatMemoryMarker,
    },
    /// Atomic pre-request record: evidence revisions and the exact decision
    /// they shaped either land together or the provider must not be called.
    GoalContextDecision {
        binding: crate::goal_context::DecisionBinding,
        versions: Vec<crate::goal_context::ContextVersion>,
    },
    /// Owner cleared the conversation. History remains auditable; subsequent
    /// context starts a new evidence epoch and cannot inherit prior directives.
    GoalContextClear,

    Message(Message),
    /// Execution metadata only. Never replayed as a message or a receipt.
    Call {
        session_id: String,
        #[serde(flatten)]
        call: call::Call,
    },
    /// One silent crossing after the named batch. Like call rows, these
    /// survive rollback and never enter the conversation. Older ordinary
    /// readers skip the unknown line. Strict memory and dynamic-goal
    /// readers can refuse unknown records to protect their provenance.
    Repeat {
        /// The session that wrote it, as a call row carries: a line that
        /// reached another session's file is refused by its reader.
        #[serde(default)]
        session_id: String,
        run_id: String,
        batch: usize,
        rung: call::RepeatRung,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        targets: Option<usize>,
        /// Registered name, empty for an unknown tool.
        tool: String,
    },
    /// Written when a run finishes, so `sessions show` can report cost without
    /// replaying the whole transcript.
    Summary {
        usage: Usage,
        turns: u32,
    },
    /// How the run went, as distinct from what it said.
    ///
    /// [`Summary`] answers "what did this cost"; this answers "did it work".
    /// The distinction earns a second record because the audience is
    /// different: cost is for a person reading `sessions show`, and this is
    /// for a machine reading many sessions at once — the sensor a
    /// harness-improvement loop needs and did not have.
    ///
    /// The gap it closes is that [`crate::agent::RunOutcome`] carries fifteen
    /// fields and the transcript kept two of them, so every chat, TUI and
    /// Slack run was *less* observable than a trigger, whose ledger recorded
    /// the rest. The signal was already computed; it was thrown away at the
    /// end of every interactive run.
    ///
    /// [`Summary`]: Record::Summary
    Outcome(RunStats),
    /// Everything that shaped the request, written each time a process
    /// attaches to the session — on creation and again on every resume.
    ///
    /// Not folded into the header, because a session resumed under different
    /// flags would make a header written at creation a lie about every turn
    /// after the first. Within one process the configuration cannot change, so
    /// one record per attach is exactly the granularity that can differ.
    Config(RunConfig),
    /// What had entered the conversation by this point.
    ///
    /// Recorded because it cannot be recovered by reading the transcript back:
    /// taint keys off *provenance* — whether a result actually came from
    /// outside — and the transcript stores only the content. Without this,
    /// resuming a session that had read a hostile page would hand the model
    /// that page again with the interlock disarmed.
    ///
    /// A checkpoint that states one axis reads the other as armed, as every
    /// stored taint does. No checkpoint at all is a different case and is
    /// unchanged: a resume starts clean, and the timeline reads unknown.
    Taint(#[serde(deserialize_with = "crate::agent::StoredTaint::deserialize")] Taint),
    /// The jail exceptions the conversation holds by this point — the whole
    /// set, so the last record is the answer.
    ///
    /// Recorded because a grant is a fact about the conversation that the
    /// messages cannot reconstruct (an owner's `/grant` is not a message at
    /// all). **`GoalAnchor`'s shape, not `Taint`'s**: written on every run,
    /// empty included, and the last one *replaces* on read. Merging taint
    /// fails closed (over-taint); merging grants fails open — a `/clear`
    /// had no wire form, and a resume brought back what the owner had ended
    /// (review of #711). Untouched by a rewrite — a compaction summarises
    /// what was said, not what a person allowed — and re-proven on load
    /// (`grant::readmit`), so a recorded path that would no longer be
    /// admitted is dropped, not trusted.
    Grants {
        #[serde(default)]
        grants: Vec<crate::grant::Grant>,
    },
    /// Durable human-confirmed intent. Kept outside rewritten message history.
    GoalAnchor {
        #[serde(default, deserialize_with = "crate::goal::de_lenient")]
        goal: Option<crate::goal::GoalRef>,
    },
    /// The conversation's messages were rewritten in place — compaction
    /// summarised the head, eviction replaced a stale result, thinning
    /// shortened an old one. An append-only file cannot express an in-place
    /// rewrite as more `Message` records: slicing "what the run added" off
    /// the end of a rewritten list skips the rebuilt head, which is exactly
    /// where the compaction summary lives, and every trace of the rewrite
    /// with it — a 2026-08-07 benchmark transcript recorded 8 assistant turns
    /// of a 28-turn run that way, starting mid-conversation with no sign a
    /// compaction had ever happened. So the record carries the whole current
    /// list, and [`Session::load`] replaces what it has accumulated so far.
    Rewrite {
        messages: Vec<Message>,
    },
    /// Blocks appended to message `index`, which is already on file and is
    /// the last message there (3a-3).
    ///
    /// The loop folds harness text — the calendar reference, the situation
    /// brief — into the outgoing user message, and every door records that
    /// message *before* the run. Before this record the fold made the run's
    /// transition a whole-transcript [`Record::Rewrite`], which copies the
    /// list and clears the taint checkpoints, so a clean early turn
    /// classified untrusted for `mecha learn`: once a day for the calendar,
    /// and on every turn whose words changed for the brief. An extension
    /// keeps every index and every checkpoint that does not cover `index`.
    ///
    /// **Lenient both ways.** A build from before this record skips the line
    /// as one it cannot parse, so it loads the message without the folded
    /// harness text — which its own loop folds again. A reader here applies
    /// an extension only when `index` names the last message it holds, and
    /// skips it with a warning otherwise, rather than grafting blocks onto
    /// the wrong message.
    Extend {
        index: usize,
        blocks: Vec<crate::message::Block>,
    },
    /// A task reader's receipt before the next request. The message
    /// itself is replayed only from the normal message stream.
    #[cfg(feature = "memory-prototype")]
    TaskRecall {
        keys: Vec<String>,
        blocks: Vec<Recalled>,
    },
    /// The exact owner block for a plan approval. Its model-facing rendering
    /// is a fixed sentence which does not contain the word "Approve".
    /// Audit only, never replayed into the conversation.
    #[cfg(feature = "memory-prototype")]
    TaskApproval {
        block: crate::message::Block,
    },
    /// The harness's notes for the run that follows (`RunContext::notes`,
    /// PERSONA-CONTEXT-DESIGN.md §5.1): sent on every request of that run,
    /// never part of the conversation. Recorded so a reader can still see
    /// what the model was told, since the messages no longer carry it.
    ///
    /// [`Session::read`] leaves it out of the conversation it rebuilds, which
    /// is the point, but arms the taint from it by the content rule: notes are
    /// no longer in the messages, and the transcript is how a torn taint
    /// record is re-derived. `TaintTimeline::from_records` does not read it:
    /// the run's own `Record::Taint`, written after it, already carries what
    /// the notes armed, and a torn one reads as unknown, never clean. A build
    /// from before this record skips the line as one it cannot parse, as with
    /// [`Record::Extend`].
    Notes {
        notes: Vec<String>,
    },
    /// A better name for this conversation than the one it was created with.
    ///
    /// **Appended, never patched.** The header is the first line of the file
    /// and [`Session::peek_meta`] reads exactly that line, which is what
    /// makes listing thousands of sessions cheap; rewriting it in place would
    /// trade an append-only store for one line of tidiness. So a rename is a
    /// record like everything else, and [`Session::read`] applies the last
    /// one it sees over the header's.
    ///
    /// A consequence worth knowing at the call sites: `peek_meta` and
    /// therefore [`Session::list`] still report the *created* title. That is
    /// deliberate rather than merely cheap — the created title is where the
    /// `web: ` / `voice: ` / `task: ` prefix that classifies a session comes
    /// from.
    ///
    /// **And that prefix *is* load-bearing, so a rename may not change it.**
    /// An earlier version of this comment said the opposite, which was the
    /// dangerous half-truth: `Session::read` applies renames, `load` is a
    /// thin wrapper over `read`, and `serve::chat`'s resume path feeds the
    /// loaded title straight to `task_withholding` — which gates
    /// `kg_task_update` on `task: ` and is how D6 (*the agent may not close
    /// its own task*) is enforced by absence. A rename that dropped the
    /// prefix would hand a resumed delegation back the tool that closes its
    /// own task. Today only `web: ` sessions are ever renamed and the rename
    /// re-stamps the prefix, so the hazard is one careless caller away
    /// rather than present — which is exactly the kind of thing that should
    /// not be guarded by a sentence in a doc comment. [`Session::read`]
    /// enforces it instead: a rename whose prefix disagrees with the
    /// header's is ignored.
    ///
    /// A struct variant, not a newtype one, because this enum is internally
    /// tagged: `#[serde(tag = "record")]` merges the variant's fields into
    /// the object beside the tag, and a bare `String` has no fields to merge
    /// — serialization fails at *runtime*, which for an append-only store is
    /// a record silently not written. Every other variant here happens to
    /// wrap a struct, so this is the first one that could have found out the
    /// hard way; `a_rename_survives_a_round_trip` is what does instead.
    Title {
        title: String,
    },
    /// How one spoken sentence was directed (`voice_direction`): the
    /// director's line, or why there was none. Written by the voice facade
    /// while the sentence is about to play, so it lands wherever the clock
    /// put it — joined to its reply by `turn`, never by position. Read by
    /// nothing that rebuilds a conversation; it is there to be studied, and
    /// read back by Listen (`Session::spoken_directions`) so a reply heard
    /// again is spoken as it was directed.
    ///
    /// A build from before this record skips the line as one it cannot
    /// parse, and loses nothing it needs.
    SpokenDirection(crate::voice_direction::SpokenDirection),
    /// A deferred call's result, arrived after the run that made it
    /// (`docs/BACKGROUND-JOBS-DESIGN.md` §2.3): it replaces the "being made"
    /// result in message `index`, which must hold a result with
    /// `tool_use_id` — a record naming the wrong message is skipped.
    ///
    /// **Appended, never a [`Record::Rewrite`]**, which clears every taint
    /// checkpoint and would cost each conversation that made a picture its
    /// provenance-gated learning. It follows [`Record::Extend`]'s rule
    /// instead: the checkpoints covering `index` and after drop, so content
    /// that arrived late never sits under a checkpoint written before it,
    /// and the delivery's own `Record::Taint`, written after this one,
    /// covers it — unknown on a torn file, never clean. Applied whether or
    /// not the id matched, so a bad record fails toward unknown too. A build
    /// from before this record skips the line and shows "being made".
    LateResult {
        index: usize,
        tool_use_id: String,
        content: String,
        #[serde(default)]
        is_error: bool,
        #[serde(default)]
        external: bool,
    },
    /// A deferred call that failed after its run closed: one more tool
    /// error for run `run`, the ordinal of that run's [`Record::Outcome`] in
    /// this file. Not a second outcome, which every corpus reader would
    /// count as a run; an ordinal, because the corpus reader
    /// ([`Session::outcomes_attributed`]) keeps no messages to join an id or
    /// a message index to. The id stays for audit (§2.3, step 4).
    LateFailure {
        run: usize,
        tool_use_id: String,
    },
    /// A note for the next run, written when a late result is delivered —
    /// "the picture you started has reached the owner" — and kept until a
    /// run takes it: the notes after the last [`Record::Outcome`] are the
    /// ones still owed (`Transcript::pending_notes`). Its own record rather
    /// than re-derived from the result, which a compaction may cut (§2.3,
    /// step 3).
    PendingNote {
        note: String,
    },
    /// What a run's programs read (`CODE-MODE-DESIGN.md` §7): every host call
    /// that ran, each under the `code` call — or the subagent call — that
    /// made it, with a pointer into the session's blob store
    /// (`tool::code::record`) and never the bytes. Written by
    /// [`Session::record_run`] after the run's messages; read back by
    /// [`Session::programs_ever`] for the grounding walk's second source.
    ///
    /// **Nothing that rebuilds a conversation reads it**, so it never enters
    /// a model's context. A struct variant, for `Title`'s reason: a newtype of
    /// a list has no fields for the internally tagged enum to merge, and
    /// would fail to serialise at runtime. A build from before this record
    /// skips the line as one it cannot parse, as with [`Record::Extend`], and
    /// loses nothing it can use.
    Program {
        calls: Vec<crate::tool::code::record::ProgramCall>,
    },
    /// A run that came back as an error and so wrote no [`Record::Outcome`]:
    /// a provider failure past its retries, a second context overflow, a
    /// failed goal binding. Before this record the file said nothing, and a
    /// reader could not tell an errored run from one still going
    /// (`APPRAISAL-INVENTORY-RESEARCH.md` §11).
    ///
    /// **Diagnostic.** Nothing that rebuilds a conversation reads it, no
    /// corpus reader counts it as a run, and no appraiser signs it yet. It
    /// carries the failure's class and never its text, which can hold a
    /// server's body. Written by the host's error path
    /// ([`Session::record_run_error`]) after the run's messages and before
    /// the taint, which stays the turn's last record. A build from before this record skips the line as one it cannot parse.
    RunError {
        #[serde(default)]
        class: RunErrorClass,
        /// Whether the host dropped the failed turn from the conversation
        /// (`Conversation::roll_back_failed_turn`) before it recorded the
        /// run. When true the turn's messages are not on file. Its call rows
        /// are: `record_run` writes what ran whatever the rollback removed.
        #[serde(default)]
        rolled_back: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended_at: Option<DateTime<Utc>>,
    },
}

/// Why a run came back as an error, as closed words: a
/// [`ProviderError`](crate::provider::retry::ProviderError)'s class with its
/// detail dropped, or one of the few other typed failures.
///
/// A wire format: a word this build does not know reads as `Other`, and a
/// new class is added here before a host writes it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunErrorClass {
    RateLimit,
    Overloaded,
    ServerError,
    Auth,
    Billing,
    ContextOverflow,
    /// The provider rejected the request; the reason it gave is not kept.
    Invalid,
    Transport,
    /// A provider that is not this machine's model was refused a local-only
    /// request.
    LocalOnly,
    /// Anything with no typed class in its chain: a failure mid-stream, a
    /// failed goal binding, a hook or store that could not be reached.
    #[default]
    #[serde(other)]
    Other,
}

impl RunErrorClass {
    /// The class of the error a run returned. Walks the whole chain, since a
    /// host may have added context around the provider's error.
    pub fn of(error: &anyhow::Error) -> Self {
        use crate::provider::retry::ProviderError;
        let typed = error.chain().find_map(|cause| {
            if cause.is::<crate::provider::LocalOnlyRefused>() {
                return Some(Self::LocalOnly);
            }
            Some(match cause.downcast_ref::<ProviderError>()? {
                ProviderError::RateLimit { .. } => Self::RateLimit,
                ProviderError::Overloaded => Self::Overloaded,
                ProviderError::ServerError => Self::ServerError,
                ProviderError::Auth => Self::Auth,
                ProviderError::Billing => Self::Billing,
                ProviderError::ContextOverflow => Self::ContextOverflow,
                ProviderError::Invalid(_) => Self::Invalid,
                ProviderError::Transport => Self::Transport,
            })
        });
        match typed {
            Some(class) => class,
            // The loop's own test, which also reads the text: no backend
            // gives an overflow a usable code.
            None if crate::agent::is_context_overflow(error) => Self::ContextOverflow,
            None => Self::Other,
        }
    }

    /// The word the record holds.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RateLimit => "rate_limit",
            Self::Overloaded => "overloaded",
            Self::ServerError => "server_error",
            Self::Auth => "auth",
            Self::Billing => "billing",
            Self::ContextOverflow => "context_overflow",
            Self::Invalid => "invalid",
            Self::Transport => "transport",
            Self::LocalOnly => "local_only",
            Self::Other => "other",
        }
    }
}

/// Whether the host kept the failed turn or dropped it before recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailedTurn {
    /// `Session::record_run` ran on the conversation as the run left it.
    Kept,
    /// `Conversation::roll_back_failed_turn` ran first.
    RolledBack,
}

/// A late failure's extra tool error, in the one place every outcome reader
/// applies it (`Session::parse`'s episode, [`Session::outcomes`],
/// [`Session::outcomes_attributed`]) — or `sessions show` and the corpus
/// would count the same run's errors differently. An ordinal past the
/// recorded runs (the run that made the call failed and wrote none) adds
/// nothing.
fn add_late_failures<T>(rows: &mut [T], runs: &[usize], stats: impl Fn(&mut T) -> &mut RunStats) {
    for &run in runs {
        if let Some(row) = rows.get_mut(run) {
            stats(row).tool_errors += 1;
        }
    }
}

/// What a run was configured with, recorded so it can be replayed.
///
/// The rule behind the field list: **anything that shapes the request or
/// constrains the run is a confound if it is not recorded.** That is not
/// theoretical here — compaction on versus off measured 1/5 against 5/5 on the
/// same task, so a replay that did not know whether compaction was enabled
/// would compare two incomparable runs and report a model regression.
///
/// The system prompt is stored in full rather than hashed. A hash tells you
/// only *that* something differed; the text lets a replay rebuild the request.
/// It is no more sensitive than the transcript sitting beside it.
///
/// The sampler is recorded only as far as it is pinned: `temperature` and
/// `seed` hold what this process *sent*, and `None` means the server chose.
/// Replay against an unpinned run has to be pass@k-shaped rather than
/// exact-match-shaped; against a pinned, seeded run driven sequentially it can
/// expect to match. (Not greedy — temperature 0.0 walks qwen3.6 into verbatim
/// repetition loops. And only sequentially: llama-server's continuous batching
/// makes concurrent requests perturb each other's numerics, seed or no seed.)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RunConfig {
    /// Preserve future schemas too: replay must not silently drop owner evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appraisal_evidence: Option<serde_json::Value>,
    /// Owner-supplied artifact fixture, bound before execution. Never provider content.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::mismatch::de_lenient"
    )]
    pub mismatch_case: Option<crate::mismatch::ArtifactCase>,
    /// Which harness produced this. The axis every replay diff is measured on.
    pub mecha_version: String,
    pub provider: String,
    pub model: String,
    pub workspace: PathBuf,
    /// The resolved text, not the path it may have come from.
    pub system_prompt: Option<String>,
    /// What the run's clock said when it started.
    ///
    /// **Recorded because it used to be readable off `system_prompt` and no
    /// longer is.** The date was a line in the prompt until it turned out that
    /// a prompt built once per process gives a daily value a daemon's
    /// lifetime; the loop now folds a calendar reference per turn from
    /// [`crate::clock`], so the prompt no longer names a day and a replay has
    /// to be told which one to stand in. Written with each `Config` record
    /// rather than once per session on purpose: one `mecha serve` session
    /// held runs on either side of midnight, which is the whole shape of the
    /// bug. A `Config` is per attach and per rebind, so this is per run only
    /// when the process is; the per-run time is [`RunStats::ended_at`].
    ///
    /// `None` on anything recorded before this field, and those replay at
    /// today's date rather than their own — a bounded fidelity limit on old
    /// records, like `RecordedCall::batch` and `::external` before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<chrono::DateTime<chrono::Utc>>,
    /// Tool names in registry order — which is the order they are sent, and the
    /// front of the cached prefix. A tool added, removed or renamed between
    /// recording and replay changes what the model could have done.
    pub tools: Vec<String>,
    /// The surface those names actually described, by hash.
    ///
    /// **Names were never enough, and the comment above says why without
    /// seeing it.** Add, remove and rename are the three that almost never
    /// happen; *re-describe* happens constantly — 49 commits touched tool
    /// definitions in three weeks of this store — and a list of names cannot
    /// see it. Tools render *before* the system prompt, so a replay was
    /// rebuilding the second half of the prefix byte-exactly and the first half
    /// from whatever the registry says today. Measured consequence: 12 of 13
    /// counterfactual probes inconclusive, deterministically, median divergence
    /// one tool call in.
    ///
    /// The specs themselves live in [`crate::surface::SurfaceStore`] — 69 KB
    /// against a 25 KB average session is why this is a citation and not the
    /// text, where `system_prompt` above is the text.
    ///
    /// **`None` is a recording from before this existed, and must never read as
    /// a match** — [`crate::surface::Fidelity`] is the three-state answer, and
    /// its `Unknown` arm is the one every session on disk today lands in.
    ///
    /// **Scope: `registry().specs()`, unfiltered — not necessarily what this
    /// turn's request actually sent.** The wire request goes through
    /// `registry.specs_for(cx.phase)`, which also applies `Phase::Plan`'s
    /// read-only filter and a loaded skill's `tools:` narrowing (matching this
    /// struct's own `tools` field, so this is not a new gap, only a named
    /// one). A run under `Plan`, or one that had a narrowing skill loaded,
    /// sent fewer specs than this hash covers — and since the surface can
    /// narrow *mid-run*, no single hash can describe every turn's request
    /// exactly. `Fidelity::Matches` here means "the full registry is
    /// unchanged since this was recorded", which is what makes a replay
    /// worth attempting; it is not a claim that the request bytes were
    /// identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_hash: Option<String>,

    // What the request looks like.
    pub effort: Option<Effort>,
    /// The temperature and seed actually sent, when the provider config pins
    /// them. Unset means the server chose, and the run is not repeatable.
    pub temperature: Option<f64>,
    pub seed: Option<u64>,
    /// The thinking level the run's template was given, in its words: the
    /// provider's `reasoning_effort` when it was sent (only to the model the
    /// entry names), else the level the model's router preset names, as this
    /// process read it (`router::preset_level`; review of #941). It shapes
    /// the request as hard as the sampler (on Inkling, `low` halved code
    /// mode's wall time and shortened persona replies about fourfold), so a
    /// replay restores it beside `temperature` and `seed` (review of #921).
    /// Unset is the template's default, or a router this process did not
    /// read. Absent on the wire when unset, so a record written by this build
    /// is byte for byte an older one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    pub thinking: bool,
    /// No effect on semantics; large effect on the token counts a replay diffs.
    pub cache_prompt: bool,
    pub max_tokens: u32,

    // Ceilings. A run that hit one looks exactly like a model that gave up.
    pub max_turns: u32,
    pub max_output_tokens: Option<u64>,
    pub max_cost_usd: Option<f64>,
    pub compact_at_tokens: Option<u64>,
    pub compact_keep_recent: usize,

    // Policy: what the model was allowed to do at all.
    /// A denied call redirects the whole trajectory, so replaying a read-only
    /// session under `--yes` compares nothing.
    pub permission_mode: PermissionMode,
    pub trifecta: TrifectaPolicy,
    /// `none` | `bwrap` | `docker` | `landlock`. Load-bearing beyond the
    /// obvious: `shell` declares *narrower* capabilities when confined, and
    /// the interlock believes them, so the same prompt can be refused in one
    /// and allowed in the other. (`landlock` never narrows `external_send` —
    /// see the sandbox module — so it patterns with `none` for the interlock
    /// while still confining files.)
    pub sandbox: String,
    pub sandbox_network: bool,

    /// Which of the closed lever set ([`crate::harness::Lever`]) this run
    /// carried **off** (except control_call, recorded separately), in
    /// `Lever::ALL`'s order. `Some(vec![])` is a run with every lever on;
    /// `None` is a run that did not record the set (written before it
    /// existed, or a name this build does not know — see
    /// [`lenient_levers`]), which is *unknown* and never read as "all on".
    ///
    /// Recorded because nothing else says it: a run with no learned-rules
    /// block looks the same whether the store was empty or the lever was
    /// off, and an experiment that cannot tell those apart cannot pair its
    /// arms (`docs/EXPERIMENT-DESIGN.md` Part II (PR #156 until it lands), *The switch set*). Computed from the switches
    /// the front-end was built with, never inferred from the effects.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_levers"
    )]
    pub levers_off: Option<Vec<crate::harness::Lever>>,
    /// This opt-in has positive polarity on the wire so old and disabled
    /// sessions keep identical bytes, and pre-control readers still know
    /// the entire levers_off list. It records the switch, before arming.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub control_call: bool,

    /// Which features this run had switched on, in `Feature::ALL` order: the
    /// switches as `feature::switched_on` reads them (a bool on whose
    /// required switch is off reads off), never the effects (`harness.rs`'s
    /// rule for levers) — `web`,
    /// `personas` and `voice` change no tool name, so `tools` cannot say.
    /// A condition of the run as much as `levers_off` is, so an experiment
    /// can tell two arms apart that differ only in a feature, and a light
    /// trial is recorded as light (FEATURES-DESIGN.md §5.1). `Some(vec![])` is
    /// a run with every feature off; `None` is unknown — recorded before the
    /// field existed, or carrying an id this build does not know. It records
    /// the switch, so a lever can still have taken the feature away for this
    /// run: `levers_off = ["mcp"]` beside `graph` here is a graph switched on
    /// and not connected, and the two fields read together.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_features"
    )]
    pub features_on: Option<Vec<crate::feature::Feature>>,

    /// [`crate::learning::rules_hash`] of the learned-rules block this run's
    /// prefix carried, and the learned rules in it by id — the pair the
    /// validation ledger keys on, recorded at render time so the two cannot
    /// disagree. Needed once loading is scoped (`docs/GOAL-SYSTEM-DESIGN.md`
    /// §17.4, §17.7 item 1): the block is a function of the run's situation,
    /// so the store's view no longer says what any one run saw. The text is
    /// still in `system_prompt`; this is what lets a reader pair the run with
    /// ledger rows without re-rendering it.
    ///
    /// `None` is a record from before the field, and reads as *unknown* —
    /// never as "no rules". A run that carried no block records the hash of
    /// the empty string and no ids: recorded and empty, which is a different
    /// fact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rule_ids: Vec<String>,
    /// Learned-rules files this run's block was rendered without, as
    /// `domain: error` ([`crate::learning::RulesCarried::skipped`], D1 in
    /// `docs/LEARNING-STORE-RESEARCH.md`). Non-empty means `rules_hash` is
    /// `None` *for this reason*, which is a different fact from a record
    /// that predates the field. It is also the one reader of the incident
    /// that outlives the fix: doctor goes quiet once the file parses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules_skipped: Vec<String>,
    /// The workspace the rules block was matched against
    /// (`RulesCarried::workspace`) — the scope key a run presented, beside
    /// the jail in `workspace` above, which is what the run was confined to.
    /// The two differ on `serve` and Slack, and a reflection stamped with
    /// the jail scoped its rule to a workspace no match presents (found on
    /// review). `None` is a record from before the field, or a run whose
    /// situation named no workspace: no key, never a guess.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_workspace: Option<PathBuf>,
    /// The surface the rules block was matched against
    /// (`RulesCarried::surface`, from `GlobalOpts::surface` alone — the
    /// test override marks the session record and never the match, so a
    /// smoke test and an `exp` trial render the block the shipped binary
    /// does) — beside `SessionMeta::kind`, which is what the session is
    /// recorded as. The two differ on the board's task door over
    /// `serve` (recorded as a task, matched as web). Lenient on read like
    /// `kind`: a surface this build cannot name costs the field, never the
    /// record. `None` is a record from before the field, or a front-end
    /// that declared none.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_lenient_kind"
    )]
    pub rules_surface: Option<SessionKind>,
    /// The goal the rules block was matched toward (`RulesCarried::goal`,
    /// from `GlobalOpts::goal` — the reference the front-end handed
    /// `prepare`), beside the conversation's goal anchor, which is what
    /// the run was for. The two differ where a hand-over resumes a session
    /// anchored to an older task, or the owner confirms a goal mid-run; a
    /// lesson stamped with the anchor would scope to a goal no match
    /// presented. A goal this build cannot name is kept verbatim
    /// ([`crate::situation::GoalKey::Unread`]) rather than read as none, so
    /// the miner stamps a key that matches nothing instead of one that
    /// matches every goal. `None` is a record from before the field, or a
    /// front-end that declared none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_goal: Option<crate::situation::GoalKey>,
    /// Which trial this run is one actor of (`docs/EXPERIMENT-DESIGN.md`
    /// §4). `None` for every ordinary run. Read off the environment the
    /// runner set (`experiment::EXPERIMENT_REF_ENV`) rather than handed in,
    /// because the runner and the child are different processes and the
    /// eleven front-ends that write this record have no other channel to
    /// it; a session carrying it can say which trial it belonged to without
    /// a scan of the experiment store, and the trial names the session
    /// back — two pointers, so neither store is the only index.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_experiment"
    )]
    pub experiment: Option<crate::experiment::ExperimentRef>,
    /// What a driven run forced (`docs/DRIVER-DESIGN.md` D1b): the leak
    /// guard, `private` at start, `trifecta = "block"`,
    /// `permission_mode = "allow"`, `prompt` as `forbid`, and what was
    /// suppressed. None of these is a [`crate::harness::Lever`], so
    /// `levers_off` cannot say they were in force. `None` on every run that
    /// is not driven, and on a record this build cannot read.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_driven"
    )]
    pub driven: Option<crate::driven::Forced>,
    /// The code library's functions `code` carried: the snapshot and the
    /// ids, which is what defines them again for a replay and what an offer
    /// is counted from. `None` on a run that carried none, and on a record
    /// this build cannot read.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_library"
    )]
    pub library: Option<crate::tool::library::Carried>,
}

/// Wire-format rule, as for `experiment`.
fn lenient_library<'de, D>(
    d: D,
) -> std::result::Result<Option<crate::tool::library::Carried>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()))
}

/// Wire-format rule, as for `experiment`.
fn lenient_driven<'de, D>(d: D) -> std::result::Result<Option<crate::driven::Forced>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()))
}

/// Wire-format rule, as for `levers_off`: a reference this build cannot
/// read is `None`, never a failed record.
fn lenient_experiment<'de, D>(
    d: D,
) -> std::result::Result<Option<crate::experiment::ExperimentRef>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()))
}

impl RunConfig {
    /// What a replay can say about the learned rules this run carried, in
    /// one line: the prefix half from this record, the mid-run half from the
    /// outcome's `delivered`. Three states and the last is the one that
    /// matters — a record from before either field existed replays with the
    /// prefix block still in `system_prompt`, and its scoped set is
    /// *unknown*, never empty (`docs/GOAL-SYSTEM-DESIGN.md` §17.7 item 1).
    pub fn rules_arm_note(&self, delivered: Option<&[Delivery]>) -> String {
        if !self.rules_skipped.is_empty() {
            return format!(
                "learned rules: unknown — the prefix block was rendered without learned \
                 rules that did not parse ({}), so which rules this run carried was not \
                 recorded",
                self.rules_skipped.join("; ")
            );
        }
        match (&self.rules_hash, delivered) {
            (None, _) => "learned rules: the prefix block as recorded in the system prompt; \
                          which rules were delivered mid-run is unknown (recorded before \
                          the run record kept it)"
                .to_string(),
            (Some(hash), None) => format!(
                "learned rules: prefix block {hash} ({} rule id(s)); the mid-run set is \
                 unknown (no outcome recorded, or one from before it was kept)",
                self.rule_ids.len()
            ),
            (Some(hash), Some(d)) => format!(
                "learned rules: prefix block {hash} ({} rule id(s)), {} delivered mid-run",
                self.rule_ids.len(),
                d.len()
            ),
        }
    }
}

impl Default for RunConfig {
    fn default() -> Self {
        RunConfig {
            appraisal_evidence: None,
            mismatch_case: None,
            mecha_version: String::new(),
            provider: String::new(),
            model: String::new(),
            workspace: PathBuf::new(),
            system_prompt: None,
            clock: None,
            tools: Vec::new(),
            tools_hash: None,
            effort: None,
            temperature: None,
            seed: None,
            reasoning_effort: None,
            thinking: false,
            cache_prompt: false,
            max_tokens: 0,
            max_turns: 0,
            max_output_tokens: None,
            max_cost_usd: None,
            compact_at_tokens: None,
            compact_keep_recent: 0,
            permission_mode: PermissionMode::Ask,
            trifecta: TrifectaPolicy::Block,
            sandbox: "none".into(),
            sandbox_network: false,
            levers_off: None,
            control_call: false,
            features_on: None,
            experiment: None,
            driven: None,
            library: None,
            rules_hash: None,
            rule_ids: Vec::new(),
            rules_skipped: Vec::new(),
            rules_workspace: None,
            rules_surface: None,
            rules_goal: None,
        }
    }
}

/// The level term of a validation receipt (`mecha validate`'s
/// `attempt_key`): [`recorded_level`], except that an entry whose server this
/// process asked and could not read (`read` is `router::levels_read`,
/// `Some(false)`) gets an explicit unknown, never nothing. Nothing is the
/// template's default, so a router down at the start of a pass would key
/// verdicts as if graded at the default and reuse them for a preset level
/// (review of #941). Unknown keys no earlier verdict, so the pass re-grades:
/// the fail-closed direction. A server never asked (off this machine, or one
/// no observed entry points at) has no read to miss, so its term is what
/// `recorded_level` says, the same rule as the session record's: a constant
/// unknown there would discard every verdict once and guard nothing after.
pub fn receipt_level(
    config: &Config,
    provider: &str,
    model: &str,
    preset: impl Fn(&str, &str) -> Option<String>,
    read: impl Fn(&str) -> Option<bool>,
) -> Option<String> {
    recorded_level(config, provider, model, preset).or_else(|| {
        let b = config.providers.get(provider)?.base_url.as_deref()?;
        (read(b) == Some(false))
            .then(|| "unknown: the router's presets could not be read".to_string())
    })
}

/// [`RunConfig::reasoning_effort`]: the entry's word when this run sent it,
/// which is only when the run's model is the one the entry names (trimmed, as
/// `OpenAiCompatible::from_config` stores it); else what `preset` says the
/// model's router preset gives it. `preset` is `router::preset_level`, a
/// parameter so a test need not write the process's snapshot.
pub fn recorded_level(
    config: &Config,
    provider: &str,
    model: &str,
    preset: impl Fn(&str, &str) -> Option<String>,
) -> Option<String> {
    let p = config.providers.get(provider)?;
    let sent = p
        .reasoning_effort
        .as_deref()
        .filter(|_| p.model.as_deref() == Some(model))
        .map(|e| e.trim().to_string());
    sent.or_else(|| p.base_url.as_deref().and_then(|b| preset(b, model)))
}

impl RunConfig {
    /// Read it off the built agent rather than off the config file, so what is
    /// recorded is what is actually being sent — flags, layered TOML and
    /// defaults already resolved.
    ///
    /// `levers_off` is the one input the agent cannot answer for itself: a
    /// subsystem that is absent leaves no trace to read off the built agent
    /// (an empty rules store and a `--no-learned-rules` produce the same
    /// prompt), so the front-end that threw the switches hands them in.
    /// Recorded sorted into [`crate::harness::Lever::ALL`]'s order, whatever
    /// order the caller collected them in.
    ///
    /// `rules` is the other: which learned rules the front-end rendered into
    /// the prompt is decided against the run's situation before the agent
    /// exists, and the ids are not recoverable from the rendered text. The
    /// front-end hands in what it rendered, or [`RulesCarried::none`] when
    /// it rendered nothing; a caller that has no answer at all leaves the
    /// record unknown, which is the fail-closed reading.
    ///
    /// [`RulesCarried::none`]: crate::learning::RulesCarried::none
    pub fn of(
        agent: &Agent,
        config: &Config,
        provider: &str,
        levers_off: &[crate::harness::Lever],
        rules: Option<&crate::learning::RulesCarried>,
    ) -> Self {
        let control_call = cfg!(feature = "memory-prototype")
            && agent.config().control_call
            && !levers_off.contains(&crate::harness::Lever::ControlCall);
        let levers_off = crate::harness::Lever::ALL
            .into_iter()
            .filter(|l| *l != crate::harness::Lever::ControlCall && levers_off.contains(l))
            .collect();
        let cfg = agent.config();
        let known = rules.filter(|r| r.skipped.is_empty());
        RunConfig {
            appraisal_evidence: agent.ctx().appraisal_evidence.as_ref().map(|b| {
                serde_json::to_value(b.snapshot()).expect("appraisal evidence serializes")
            }),
            mismatch_case: None,
            mecha_version: crate::VERSION.to_string(),
            provider: provider.to_string(),
            model: agent.model().to_string(),
            workspace: agent.ctx().workspace.clone(),
            system_prompt: agent.system().map(str::to_string),
            clock: Some(agent.now()),
            tools: agent
                .registry()
                .iter()
                .map(|t| t.name().to_string())
                .collect(),
            // Best-effort: recording the surface is bookkeeping beside a run,
            // and a full disk must not stop the run. A session that could not
            // record one carries no hash and reads back as `Unknown`, which is
            // exactly true rather than a silent downgrade.
            tools_hash: crate::surface::SurfaceStore::open_default()
                .and_then(|s| s.record(&agent.registry().specs()).ok()),
            effort: cfg.effort,
            temperature: config.providers.get(provider).and_then(|p| p.temperature),
            seed: config.providers.get(provider).and_then(|p| p.seed),
            reasoning_effort: recorded_level(
                config,
                provider,
                agent.model(),
                crate::provider::router::preset_level,
            ),
            thinking: cfg.thinking,
            cache_prompt: cfg.cache_prompt,
            max_tokens: cfg.max_tokens,
            max_turns: cfg.max_turns,
            max_output_tokens: cfg.max_output_tokens,
            max_cost_usd: cfg.max_cost_usd,
            compact_at_tokens: cfg.compact_at_tokens,
            compact_keep_recent: cfg.compact_keep_recent,
            permission_mode: config.tools.permission_mode,
            trifecta: config.security.trifecta,
            sandbox: config.sandbox.kind.as_str().to_string(),
            sandbox_network: config.sandbox.network,
            levers_off: Some(levers_off),
            control_call,
            // The switches the run was built with: `[features]` is the global
            // file's (stripped from project layers) or a trial home's own.
            features_on: Some(crate::feature::switches_on(config)),
            experiment: crate::experiment::ExperimentRef::from_env(),
            // Set by the one front-end that forces it (`mecha run`), as
            // `mismatch_case` is: the agent cannot answer for it.
            driven: None,
            library: agent.library_carried().cloned(),
            // A block rendered past a skipped file is not a measurement of
            // the rule set: unknown, never the hash of what was left.
            rules_hash: known.map(|r| r.hash.clone()),
            rule_ids: known.map(|r| r.rule_ids.clone()).unwrap_or_default(),
            rules_skipped: rules
                .map(|r| {
                    r.skipped
                        .iter()
                        .map(|s| format!("{}: {}", s.domain, s.error))
                        .collect()
                })
                .unwrap_or_default(),
            rules_workspace: rules.and_then(|r| r.workspace.clone()),
            rules_surface: rules.and_then(|r| r.surface),
            rules_goal: rules.and_then(|r| r.goal.clone()),
        }
    }
}

/// One learned rule handed to the model mid-run: which, and on what turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub rule_id: String,
    pub turn: u32,
}

/// How a run went, in numbers a machine can compare across sessions.
///
/// Every field is a deterministic count taken from
/// [`crate::agent::RunOutcome`] — nothing here is a model's opinion, and
/// nothing is derived from the *content* of a tool result. That is the
/// property that lets this be an input to automated grading: a counter
/// carries no instructions, so a corpus of these cannot be an injection
/// surface the way a corpus of transcript excerpts would be.
///
/// Every field defaults, so a session written before this record existed
/// loads, and a field added later does not invalidate the ones already
/// recorded.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunStats {
    #[serde(default)]
    pub turns: u32,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// False when `usage` is a lower bound rather than a measurement.
    #[serde(default)]
    pub usage_complete: bool,
    /// Why the loop stopped. The single most informative field here: it
    /// separates "the model decided it was done" from every way the harness
    /// cut it short, and none of that is visible in the answer text.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_stop_cause"
    )]
    pub stop_cause: Option<crate::agent::StopCause>,
    #[serde(default)]
    pub exhausted: bool,
    /// The model stopped of its own accord with its last call failed.
    #[serde(default)]
    pub ended_on_failed_call: bool,
    /// Tool calls attempted, and how they went. `errors` counts the
    /// environment refusing (including a call to a tool that does not exist);
    /// `denied` counts a human or a policy refusing, which is the harness
    /// working and must not be averaged in with failure.
    #[serde(default)]
    pub tool_calls: u32,
    #[serde(default)]
    pub tool_errors: u32,
    #[serde(default)]
    pub tool_denied: u32,
    #[serde(default)]
    pub tool_staged: u32,
    #[serde(default)]
    pub malformed_tool_args: u32,
    #[serde(default)]
    pub blocked_sends: u32,
    #[serde(default)]
    pub compactions: u32,
    /// Times a prompt was refused as too large and the run recovered.
    ///
    /// **`Option`, unlike every other counter here, and the difference is the
    /// point.** This field exists to be a *baseline* — the thing a change
    /// claiming to predict overflows is measured against — so the measurement
    /// spans the moment it was introduced. A row written before that knows
    /// nothing, and a plain `u32` would read it as a run that overflowed zero
    /// times, silently diluting the very rate it was added to establish.
    /// `None` says the sensor was not there. Absent is not zero, the rule
    /// [`crate::homeostat`] and [`crate::backlog`] both state at length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_overflows: Option<u32>,
    /// Notices sent. New runs record zero, even if detection is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boredom_notices: Option<u32>,
    /// Crossings and highest rung. Absent before silent detection or when
    /// disabled, distinct from an observed run with no crossings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boredom_rungs: Option<crate::boredom::Rungs>,
    /// Separate from the acting run's usage, including in a fold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<ControlStats>,
    /// How many step-escalation candidates (`GOAL-SYSTEM-DESIGN.md` §5.5)
    /// actually spent a quarantined call this run. `boredom_rungs`'s own
    /// reason: the pre-filter's thresholds are argued, not measured, and a
    /// row from before the mechanism existed knows nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_escalations_attempted: Option<u32>,
    /// Of those, how many came back `revise_plan`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_escalations_revised: Option<u32>,
    /// Plan steps completed with no call behind them, and completed steps
    /// set back to in progress — the null-step and restart counters
    /// `GOAL-SYSTEM-DESIGN.md` §17.7 item 2 says must be read before a
    /// mid-run rule delivery is switched on. `Option` on `boredom_rungs`'s
    /// rule: a row from before the sensor knows nothing and must not read
    /// as a run with none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_nulls: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_reopens: Option<u32>,
    /// Completed-step transitions — the denominator: a run that completed
    /// no step had no plan the two above could speak to, and the corpus
    /// reads their rates over runs with at least one, not over every run
    /// since the sensor shipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_completions: Option<u32>,
    /// Of those, completions whose span could be measured — started and
    /// completed in this run, so a null was possible. The null rate's
    /// denominator; a run with completions and none of these could not
    /// have registered a null and must not dilute it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_measured: Option<u32>,
    /// The goal the owner confirmed for this run, and the plan writes
    /// judged against it — `GOAL-SYSTEM-DESIGN.md` §17.7 item 4's sensor.
    /// The anchor is lenient on read like every goal reference in a record;
    /// the counts are `Option` on `step_nulls`'s rule, so a row from before
    /// the sensor reads unknown and never as a run that never drifted.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::goal::de_lenient"
    )]
    pub goal_anchor: Option<crate::goal::GoalRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_plan_writes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_drift_writes: Option<u32>,
    /// Plan writes that named no goal while an anchor stood — kept apart
    /// from `goal_drift_writes` so a forgotten `serves` is never read as a
    /// change of goal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_unnamed_writes: Option<u32>,
    /// Learned rules the harness delivered *during* the run, by id and the
    /// turn they landed on (not the voice facade's `delivered`, which says a
    /// reply's words reached the socket) — the situational half of what the run carried,
    /// beside the prefix half on `RunConfig::rules_hash`
    /// (`docs/GOAL-SYSTEM-DESIGN.md` §17.7 item 1). Pointers only, the taint
    /// snapshot's shape: never the rule text.
    ///
    /// `Some(vec![])` is a run that delivered nothing, which every run does
    /// today — the loop has no delivery path yet (§17.7 item 2 ships it off
    /// by default when it exists) — and the field is written so a replay can
    /// tell that from `None`, a record from before the field, whose scoped
    /// set is *unknown* and must never read as empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered: Option<Vec<Delivery>>,
    /// Declared post-condition checks the loop ran, and how many passed,
    /// counted from `step::CHECK_TRACE`. Refused, staged, unavailable and
    /// unrunnable checks contribute to neither. Harness checks are excluded from model-work
    /// counters and `ended_on_failed_call`; their own signed discrepancy is
    /// recorded separately. `None` means a record predating this measurement,
    /// never a run with zero checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_declared: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_passed: Option<u32>,
    /// Code mode's counters (`CODE-MODE-DESIGN.md` §7, "Counters"), each
    /// counted from the `code` calls' `ToolCallTrace::program`: programs
    /// run, those that did not run to their end for a reason other than a
    /// Stop, their sub-call passes, the input tokens those passes read, the
    /// `peek` and `str[n]` bytes handed to programs, and the programs a
    /// budget ended (a backstop, or an uncaught host `LimitError:`). The
    /// passes' whole usage is in `usage` beside the run's own turns. `Option`
    /// on `context_overflows`' rule: a row from before the sensor knows
    /// nothing, and must never read as a run that ran no program.
    ///
    /// **`subcall_tokens` and `peeked_bytes` saturate at `u32::MAX`** here,
    /// where `ProgramStats` counts them in `u64`: a row that reads the
    /// maximum is "at least that many", never the exact figure, and the
    /// trace entry's own count is the one to ask (review of #774).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub programs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_errors: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subcalls: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subcall_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peeked_bytes: Option<u32>,
    /// Bytes of tool results the run's programs were handed
    /// (`ProgramStats::read_bytes`), saturating as `peeked_bytes` does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_read_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_stops: Option<u32>,
    /// The conditions this run happened under, when the front-end asked for
    /// them. Recorded here rather than derived later because a run
    /// reconstructed against *today's* machine state is measuring the
    /// afternoon — see `GOAL-SYSTEM-DESIGN.md` §12.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homeostat: Option<crate::homeostat::Homeostat>,
    /// The situation brief the run started with (`APPRAISAL-WIRING-DESIGN.md`
    /// B1, built as 1h): the goal chain, the board as counts and pointers,
    /// each pending commitment, local time and quiet hours, seats, runs in
    /// flight, slot occupancy, a voice call, the budget. Recorded, never
    /// sent (`crate::brief`). `None` on a row from before the field, on a
    /// front-end that assembles none, and on a brief this build cannot read
    /// (`brief::lenient_brief`) — each field inside is lenient on its own,
    /// so a variant a later build adds costs that field, not the brief.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::brief::lenient_brief"
    )]
    pub brief: Option<Box<crate::brief::SituationBrief>>,
    /// How the run's first request met the server's cache, against the
    /// conversation's previous request: kept, rebuilt after a change, or lost
    /// with nothing changed, and after how long idle (`cache_lens::ResumeCache`).
    /// The sensor `docs/IDLE-CACHE-DESIGN.md` reads before anything saves a
    /// chat's state to disk. `None` on a row from before it, with caching off,
    /// and on a record this build cannot read — costing the field, never the
    /// row, on `brief`'s rule.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::brief::lenient"
    )]
    pub resume_cache: Option<crate::cache_lens::ResumeCache>,
    /// What had entered the conversation by the end. Recorded here as well as
    /// in [`Record::Taint`] because this record is read on its own, by a
    /// reader that is counting rather than reconstructing.
    #[serde(default)]
    pub taint: Taint,
    /// Wall-clock seconds the run took, from `RunOutcome::duration_secs`.
    /// `None` on a row written before the field existed — never zero, a
    /// run that took no time is not a thing this store has seen — and on
    /// a fold where any row lacked it, because a partial sum understates
    /// and would read as a shorter run rather than an unknown one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f64>,
    /// When the outcome was recorded: the one per-run clock a transcript
    /// carries. A `Config`'s clock is written per process attach and per
    /// router rebind, so a chat held open for days had no time on its later
    /// turns, and a reading that orders turns across chats
    /// (`persona::initiative`) could only place them at the chat's start.
    /// Set by [`Session::record_outcome`], never by `of_run`, so a fold or
    /// a replay does not invent one. `None` on a row from before it.
    ///
    /// **The machine's wall clock, on purpose, not the run's
    /// [`crate::clock::Clock`]**: it records when the row was written, as
    /// `SessionMeta::created_at` does. A fixture clock replaces the world the
    /// model is told about (`setup::run_clock`), so under an experiment arm
    /// `Config.clock` holds the fixture's day while this holds the operator's;
    /// a reader ordering an arm's runs in its designed world reads
    /// `Config.clock`, and one ordering what happened on this machine reads
    /// this (review of #812).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ControlStats {
    pub calls: usize,
    pub answered: usize,
    pub wall_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
}

impl ControlStats {
    pub(crate) fn merge(&mut self, other: Self) {
        // A missing measurement on any sent pass leaves the total unknown.
        let sum = |a: Option<u64>, b: Option<u64>| match (self.calls, other.calls) {
            (0, _) => b,
            (_, 0) => a,
            _ => a.zip(b).map(|(a, b)| a.saturating_add(b)),
        };
        self.input_tokens = sum(self.input_tokens, other.input_tokens);
        self.output_tokens = sum(self.output_tokens, other.output_tokens);
        self.calls += other.calls;
        self.answered += other.answered;
        self.wall_ms = self.wall_ms.saturating_add(other.wall_ms);
    }
}

impl RunStats {
    /// Fold another run's outcome in.
    ///
    /// An *episode* — a replayed session, a multi-turn eval case, a batch item
    /// — is several runs on one conversation, and is one row. Counters sum,
    /// because the episode really did spend all of it. Three fields do not,
    /// and the split is the whole reason this is a method rather than a loop
    /// at each call site:
    ///
    /// - `stop_cause`, `exhausted` and `ended_on_failed_call` describe how the
    ///   episode *ended*, so the last run wins. An episode whose first turn
    ///   ended on a failure and whose second recovered has not finished over
    ///   a failure, and summing would say it had.
    /// - `taint` merges and never resets: it is a property of the
    ///   conversation, and a later clean run does not un-read what an earlier
    ///   one read.
    /// - `usage_complete` is an AND: one lower-bound turn makes the total a
    ///   lower bound.
    pub fn absorb(&mut self, o: &crate::agent::RunOutcome) {
        self.merge(&RunStats::of_run(o));
    }

    /// Fold another *row* in, by the rules above.
    ///
    /// Same code as `absorb`, deliberately: an episode is several runs, and
    /// something has to be able to rebuild one from the rows a session
    /// recorded — a replay measurement sizes its priority signal that way, and it
    /// has to fold exactly as the arm it will be compared against does. Two
    /// spellings of this is how a measurement arm and the thing it measures
    /// stop being comparable without anyone noticing.
    ///
    /// `homeostat`'s *conditions* are untouched, as they always were: load,
    /// memory, the backlog level and the guilt read off it belong to the run
    /// that sampled them, and an episode's several runs happened under
    /// several. The first one set keeps those. **`backlog_delta` is the
    /// exception and is summed**, because it is an act rather than a
    /// condition — what the run did to the queue — and keeping the first
    /// row's silently discarded every later run's, which for a session that
    /// parks a question is the resume that clears it (found on review: the
    /// commitment channel was reading run 1's delta as the session's).
    /// Each charter reading's per-item `delta` is summed on the same rule,
    /// joined by sensor, while the reading beside it stays the first run's.
    /// Two consequences to know before reading the two fields together:
    /// the per-commitment guilt (`commitments`) and its `anticipated_guilt`
    /// readout stay the first sampling run's — what it inherited — (as does
    /// a pre-1f row's `guilt_after_relief`, that level folded with *that
    /// run's own* delta) while `backlog_delta` becomes the episode's sum, so
    /// on a resumed session no guilt field describes the same act as the
    /// delta beside it; and a first run with no homeostat at all takes a later
    /// run's whole snapshot, so "the first run's conditions" means the
    /// first run that sampled any.
    pub fn merge(&mut self, other: &RunStats) {
        match (&mut self.homeostat, &other.homeostat) {
            (Some(mine), Some(theirs)) => {
                mine.backlog_delta = match (mine.backlog_delta, theirs.backlog_delta) {
                    (Some(a), Some(b)) => Some(a.plus(&b)),
                    (a, b) => a.or(b),
                };
                // Each charter line's per-run delta is an act too, summed
                // on the same rule; the reading beside it stays the first
                // run's condition. Joined by sensor, so a line whose
                // setpoint was edited between the runs keeps its own.
                if let (Some(mine), Some(theirs)) = (&mut mine.charter, &theirs.charter) {
                    for r in mine.iter_mut() {
                        if let Some(t) = theirs.iter().find(|t| {
                            t.line == r.line && t.kind == r.kind && t.setpoint == r.setpoint
                        }) {
                            r.delta = crate::backlog::Flow::plus(r.delta, t.delta);
                        }
                    }
                }
            }
            (None, Some(theirs)) => self.homeostat = Some(theirs.clone()),
            _ => {}
        }
        // A condition, like the homeostat's: the first run that assembled
        // one keeps it — an episode's later runs started in later situations,
        // and a fold that kept the last would describe a start that is not
        // the episode's.
        if self.brief.is_none() {
            self.brief = other.brief.clone();
        }
        // The same: an episode resumed once, at its start.
        if self.resume_cache.is_none() {
            self.resume_cache = other.resume_cache.clone();
        }
        self.turns += other.turns;
        self.usage.add(&other.usage);
        self.cost_usd = match (self.cost_usd, other.cost_usd) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.usage_complete &= other.usage_complete;
        // Last wins, `None` included. Keeping an earlier cause when the
        // final row has none would invent the one fact the field is about —
        // doctor's rule for the same value: unrecorded is unknown, never
        // assumed complete.
        self.stop_cause = other.stop_cause;
        // Unlike the counters below, *not* `or`: a sum missing one run's
        // time is a shorter episode, not a partly known one.
        self.duration_secs = match (self.duration_secs, other.duration_secs) {
            (Some(a), Some(b)) => Some(a + b),
            _ => None,
        };
        // Last wins, `None` included, as `stop_cause`: an episode ended when
        // its last run did, and a last run with no clock leaves it unknown.
        self.ended_at = other.ended_at;
        self.exhausted = other.exhausted;
        self.ended_on_failed_call = other.ended_on_failed_call;
        self.tool_calls += other.tool_calls;
        self.tool_errors += other.tool_errors;
        self.tool_denied += other.tool_denied;
        self.tool_staged += other.tool_staged;
        self.malformed_tool_args += other.malformed_tool_args;
        self.blocked_sends += other.blocked_sends;
        self.compactions += other.compactions;
        // Summed through the `Option`, on `cost_usd`'s shape above: a live run
        // always knows its own count, so the `None` case only arises folding a
        // row read back off disk, and `or` keeps whichever arm had a sensor.
        // On `merge` rather than in `of_run` alone, so that `episode_stats` —
        // which rebuilds an episode from recorded rows — folds it too.
        self.context_overflows = match (self.context_overflows, other.context_overflows) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        // Same shape, same reason: a live run always knows its own count, and
        // omitting this arm left a session's later runs' notices silently
        // discarded — `fold` seeds from the first row and this method never
        // touched the field, so it kept whatever the first row carried
        // forever regardless of how many more rows followed.
        self.boredom_notices = match (self.boredom_notices, other.boredom_notices) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        if let Some(cost) = other.control {
            self.control.get_or_insert_default().merge(cost);
        }
        // Keep historical notices separate even in a mixed episode.
        if let Some(rungs) = other.boredom_rungs {
            let total = self.boredom_rungs.get_or_insert_default();
            total.count = total.count.saturating_add(rungs.count);
            total.highest = total.highest.max(rungs.highest);
        }
        // Same shape as boredom_notices, same reason.
        self.checks_declared = match (self.checks_declared, other.checks_declared) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.checks_passed = match (self.checks_passed, other.checks_passed) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        // Code mode's counters, on the same shape and for the same reason.
        let sum = |a: Option<u32>, b: Option<u32>| match (a, b) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        };
        self.programs = sum(self.programs, other.programs);
        self.program_errors = sum(self.program_errors, other.program_errors);
        self.subcalls = sum(self.subcalls, other.subcalls);
        self.subcall_tokens = sum(self.subcall_tokens, other.subcall_tokens);
        self.peeked_bytes = sum(self.peeked_bytes, other.peeked_bytes);
        self.program_read_bytes = sum(self.program_read_bytes, other.program_read_bytes);
        self.budget_stops = sum(self.budget_stops, other.budget_stops);
        self.step_escalations_attempted = match (
            self.step_escalations_attempted,
            other.step_escalations_attempted,
        ) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.step_escalations_revised = match (
            self.step_escalations_revised,
            other.step_escalations_revised,
        ) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.step_nulls = match (self.step_nulls, other.step_nulls) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.step_reopens = match (self.step_reopens, other.step_reopens) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.step_completions = match (self.step_completions, other.step_completions) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.step_measured = match (self.step_measured, other.step_measured) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        // The later run's anchor stands: an answer re-anchors, and the
        // resume that carries it is the later run by construction.
        if other.goal_anchor.is_some() {
            self.goal_anchor = other.goal_anchor.clone();
        }
        self.goal_plan_writes = match (self.goal_plan_writes, other.goal_plan_writes) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.goal_drift_writes = match (self.goal_drift_writes, other.goal_drift_writes) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.goal_unnamed_writes = match (self.goal_unnamed_writes, other.goal_unnamed_writes) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.delivered = match (self.delivered.take(), &other.delivered) {
            (Some(mut a), Some(b)) => {
                a.extend(b.iter().cloned());
                Some(a)
            }
            (a, b) => a.or_else(|| b.clone()),
        };
        self.taint.merge(other.taint);
    }

    /// Fold a session's recorded rows into the episode they describe.
    ///
    /// The seed is the first row rather than `default()`, because
    /// `usage_complete` is ANDed down — starting from the default's `false`
    /// would make every folded episode a lower bound.
    pub fn fold(rows: impl IntoIterator<Item = RunStats>) -> Option<RunStats> {
        let mut folded: Option<RunStats> = None;
        for row in rows {
            match &mut folded {
                Some(acc) => acc.merge(&row),
                None => folded = Some(row),
            }
        }
        folded
    }

    /// One run's outcome as a row, before any folding.
    fn of_run(o: &crate::agent::RunOutcome) -> RunStats {
        // Every `code` call's program, a declared check's included: a
        // program's passes and bytes were spent whichever asked for it.
        let programs = o.tool_calls.iter().filter_map(|c| c.program.as_ref());
        let work = crate::step::Work::of(&o.tool_calls);
        RunStats {
            turns: o.turns,
            usage: o.usage.clone(),
            cost_usd: o.cost_usd,
            usage_complete: o.usage_complete,
            stop_cause: Some(o.stop_cause),
            exhausted: o.exhausted,
            ended_on_failed_call: o.ended_on_failed_call,
            duration_secs: o.duration_secs,
            // Stamped where the row is recorded, never here.
            ended_at: None,
            tool_calls: o
                .tool_calls
                .iter()
                .filter(|c| c.name != crate::step::CHECK_TRACE)
                .count() as u32,
            // `denied` is excluded, and the exclusion has to be written out: a
            // denied trace carries `is_error: true` too, so filtering on
            // `is_error` alone counts every refusal as an environment failure
            // and averages "the harness working" into the rate the candidate
            // gate and doctor both threshold on.
            tool_errors: o
                .tool_calls
                .iter()
                .filter(|c| {
                    c.name != crate::step::CHECK_TRACE && (c.unknown || (c.is_error && !c.denied))
                })
                .count() as u32,
            tool_denied: o
                .tool_calls
                .iter()
                .filter(|c| c.name != crate::step::CHECK_TRACE && c.denied)
                .count() as u32,
            tool_staged: o
                .tool_calls
                .iter()
                .filter(|c| c.name != crate::step::CHECK_TRACE && c.staged)
                .count() as u32,
            malformed_tool_args: o.malformed_tool_args,
            blocked_sends: o.blocked_sends,
            compactions: o.compactions,
            // `Some`, never `None`: a live run always knows its own count, and
            // the `None` case exists only for rows written before the sensor.
            context_overflows: Some(o.context_overflows),
            boredom_notices: Some(o.boredom_notices),
            boredom_rungs: o.boredom_rungs,
            control: o.control,
            step_escalations_attempted: Some(o.step_escalations_attempted),
            step_escalations_revised: Some(o.step_escalations_revised),
            step_nulls: Some(o.step_nulls),
            step_reopens: Some(o.step_reopens),
            step_completions: Some(o.step_completions),
            step_measured: Some(o.step_measured),
            goal_anchor: o.goal_anchor.clone(),
            goal_plan_writes: Some(o.goal_plan_writes),
            goal_drift_writes: Some(o.goal_drift_writes),
            goal_unnamed_writes: Some(o.goal_unnamed_writes),
            // `Some(empty)`, and written by this build on purpose: the loop
            // delivers no rule mid-run yet, and a record that says so is what
            // keeps a later replay from reading the absence as unknown.
            delivered: Some(Vec::new()),
            checks_declared: Some(work.checks_declared),
            checks_passed: Some(work.checks_passed),
            programs: Some(programs.clone().count() as u32),
            program_errors: Some(programs.clone().filter(|p| p.failed()).count() as u32),
            subcalls: Some(
                programs
                    .clone()
                    .map(|p| p.subcalls)
                    .fold(0, u32::saturating_add),
            ),
            subcall_tokens: Some(
                programs
                    .clone()
                    .map(|p| u32::try_from(p.subcall_tokens).unwrap_or(u32::MAX))
                    .fold(0, u32::saturating_add),
            ),
            peeked_bytes: Some(
                programs
                    .clone()
                    .map(|p| u32::try_from(p.peeked_bytes).unwrap_or(u32::MAX))
                    .fold(0, u32::saturating_add),
            ),
            program_read_bytes: Some(
                programs
                    .clone()
                    .map(|p| u32::try_from(p.read_bytes).unwrap_or(u32::MAX))
                    .fold(0, u32::saturating_add),
            ),
            budget_stops: Some(programs.filter(|p| p.budget_stop).count() as u32),
            homeostat: o.homeostat.clone(),
            brief: o.brief.clone().map(Box::new),
            resume_cache: o.resume_cache.clone(),
            taint: o.taint,
        }
    }
}

impl From<&crate::agent::RunOutcome> for RunStats {
    fn from(o: &crate::agent::RunOutcome) -> Self {
        // `usage_complete` starts true and is ANDed down, so the default's
        // `false` would make every single-run row a lower bound.
        RunStats::of_run(o)
    }
}

/// Which front-end opened a session — the surface it was used through, not
/// what it was about.
///
/// **Written by the front-end, never inferred.** Before this field existed
/// the only way to tell a smoke test from use was the workspace path, and
/// `docs/APPRAISAL-RESEARCH.md` §1 found 46 of 143 appraised sessions were
/// development runs from a mecha checkout or a scratch directory: the
/// instrument built to measure whether the appraisal labels were degenerate
/// was measuring the harness's own test runs. A corpus reader can now ask
/// for one surface, and `Test` is excluded from every corpus readout unless
/// asked for by name.
///
/// **A closed enum written to an append-only store is a wire format**: a
/// kind this binary does not know reads as `None` ([`de_lenient_kind`]),
/// never as a failed record, and a row from before the field reads as `None`
/// too — unknown, not any particular surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    /// `mecha run`, one shot.
    Run,
    /// `mecha chat`, the readline REPL.
    Chat,
    /// `mecha tui`.
    Tui,
    /// `mecha serve`'s chat page.
    Web,
    /// The voice pipeline over `mecha serve`.
    Voice,
    /// A delegated board task (`mecha tasks work`, the web board's *ask*).
    Task,
    /// A scheduled prompt (`mecha trigger run`).
    Trigger,
    /// A front-door triage run.
    Frontdoor,
    /// A mail-driven run (`mecha mail` drafting verbs).
    Mail,
    /// A Slack thread.
    Slack,
    /// A smoke test or a development run. Set by [`SESSION_KIND_ENV`] over
    /// whatever the front-end would have written — the one override, and it
    /// only ever narrows toward this variant.
    Test,
    /// One actor of an experiment trial, marked by `mecha exp` on the child
    /// runs it spawns into a trial home (`experiment.rs`, D13). Hidden from
    /// the real store's readers like `Test`; admitted by default only in a
    /// home carrying `experiment::HOME_MARKER`.
    Experiment,
    /// A run whose principal is another agent rather than the owner: a
    /// stronger model driving mecha on real work, in the real home
    /// (`docs/DRIVER-DESIGN.md`, D1). Worth studying, and not the owner's
    /// usage, so every corpus reader hides it by default, as it hides
    /// `Test`, and admits it only when asked by name. Unlike `Experiment`,
    /// no home admits it by default: a driven run lives in the owner's
    /// store, beside the sessions it must not be mistaken for.
    Driven,
}

/// Environment variable that marks every session a process opens as one of
/// the corpus marks: [`SessionKind::Test`], [`SessionKind::Experiment`] or
/// [`SessionKind::Driven`]. Any other value is ignored with a warning: the
/// override exists so a harness can label its own runs, not so a caller can
/// claim a surface it is not.
pub const SESSION_KIND_ENV: &str = "MECHA_SESSION_KIND";

static KIND_ENV_IGNORED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// For test binaries outside this crate (whose `cfg(test)` this crate does
/// not see): ignore [`SESSION_KIND_ENV`] for the rest of the process, as
/// this crate's own unit tests do. **The direction, plainly:** it drops the
/// override, so a session keeps its surface kind and is *admitted* to the
/// corpus where the mark would have hidden it as `test`. That is the
/// dangerous direction for a live binary, which is why it is hidden, named
/// for tests, and called by nothing but test code. One bit for the whole
/// test binary, latched by whichever test calls it first: a test that
/// reads a session's kind must call it at its own top, never rely on
/// another test having done so — or the CI leg that exports the mark sees
/// a scheduling race rather than a deterministic failure.
#[doc(hidden)]
pub fn ignore_kind_env_for_tests() {
    KIND_ENV_IGNORED.store(true, std::sync::atomic::Ordering::Relaxed);
}

impl SessionKind {
    pub const ALL: [SessionKind; 13] = [
        SessionKind::Run,
        SessionKind::Chat,
        SessionKind::Tui,
        SessionKind::Web,
        SessionKind::Voice,
        SessionKind::Task,
        SessionKind::Trigger,
        SessionKind::Frontdoor,
        SessionKind::Mail,
        SessionKind::Slack,
        SessionKind::Test,
        SessionKind::Experiment,
        SessionKind::Driven,
    ];

    /// The wire form — `serde`'s own `snake_case`, spelled out for callers
    /// that need a bare `&str` (a `--kind` flag, a table column).
    pub fn as_str(self) -> &'static str {
        match self {
            SessionKind::Run => "run",
            SessionKind::Chat => "chat",
            SessionKind::Tui => "tui",
            SessionKind::Web => "web",
            SessionKind::Voice => "voice",
            SessionKind::Task => "task",
            SessionKind::Trigger => "trigger",
            SessionKind::Frontdoor => "frontdoor",
            SessionKind::Mail => "mail",
            SessionKind::Slack => "slack",
            SessionKind::Test => "test",
            SessionKind::Experiment => "experiment",
            SessionKind::Driven => "driven",
        }
    }

    /// The record half of the two parsing policies `goal::GoalRef` set: an
    /// unrecognised word is `None`, never an error.
    pub fn parse_lenient(s: &str) -> Option<Self> {
        SessionKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// [`SESSION_KIND_ENV`], read: one of the three corpus marks when the
    /// variable names one, `None` otherwise. The override only ever narrows
    /// toward a mark that every reader hides by default, so there is nothing
    /// else it could return.
    pub fn test_override() -> Option<SessionKind> {
        // Unit tests are hermetic to a smoke-test mark exported in the shell
        // running them: a developer who set `MECHA_SESSION_KIND=test` for a
        // live run saw 28 tests fail, every session they wrote relabelled.
        // The kind probe, which tests this very read, opts back in.
        if KIND_ENV_IGNORED.load(std::sync::atomic::Ordering::Relaxed)
            || (cfg!(test) && std::env::var_os("MECHA_KIND_PROBE_EXPECT").is_none())
        {
            return None;
        }
        match std::env::var(SESSION_KIND_ENV) {
            Ok(v) if v == SessionKind::Test.as_str() => Some(SessionKind::Test),
            // `mecha exp` marks the child runs it spawns into a trial home
            // (D13), and a driver marks the runs it opens on real work
            // (`DRIVER-DESIGN.md` D1). All three are marks a *process* puts
            // on a session, not surfaces a person opened, and each is hidden
            // from every reader by default, which is why the list is these
            // three and no more: a mark that a reader admitted by default
            // would let the variable widen a population, not narrow it.
            Ok(v) if v == SessionKind::Experiment.as_str() => Some(SessionKind::Experiment),
            Ok(v) if v == SessionKind::Driven.as_str() => Some(SessionKind::Driven),
            Ok(v) if !v.is_empty() => {
                tracing::warn!(
                    "{SESSION_KIND_ENV}={v:?} ignored: only `test`, `experiment` and `driven` may override a session's kind"
                );
                None
            }
            _ => None,
        }
    }
}

impl std::str::FromStr for SessionKind {
    type Err = anyhow::Error;

    /// The model-facing/flag half: a bad word is an error naming the choices.
    fn from_str(s: &str) -> Result<Self> {
        SessionKind::parse_lenient(s).ok_or_else(|| {
            let choices: Vec<&str> = SessionKind::ALL.iter().map(|k| k.as_str()).collect();
            anyhow::anyhow!("unknown session kind {s:?}; one of {}", choices.join(", "))
        })
    }
}

/// Read a session kind out of a record, leniently — see [`SessionKind`].
pub fn de_lenient_kind<'de, D>(d: D) -> std::result::Result<Option<SessionKind>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    // `Value`, not `String`: a kind that is a number or an object (a newer
    // binary's shape, a hand edit) must cost the field and never the
    // record, and `Option<String>` would fail the whole `meta` row on it
    // (found on review).
    Ok(Option::<serde_json::Value>::deserialize(d)?
        .as_ref()
        .and_then(|v| v.as_str())
        .and_then(SessionKind::parse_lenient))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub created_at: DateTime<Utc>,
    pub provider: String,
    pub model: String,
    pub workspace: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The surface that opened this session. `None` on a row from before the
    /// field existed, or one written by a newer binary with a kind this one
    /// cannot name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_lenient_kind"
    )]
    pub kind: Option<SessionKind>,
}

impl SessionMeta {
    /// Whether a reader that copies a transcript's content out by default —
    /// `reflect` into the learning store, `distill` into the knowledge graph
    /// — takes this session. The population `runlog::Scan::default` admits:
    /// never a `Test` session (a smoke test or a development run), and an
    /// `Experiment` session only in the experiment home it belongs to, where
    /// every reader admits it (`experiment::in_experiment_home`).
    ///
    /// Why it exists: `runlog` honoured the mark while `reflect` and
    /// `distill` did not, so a test run marked exactly as documented was
    /// still mined for lessons and pushed into the graph
    /// (`INCOGNITO-DESIGN.md` §3.2). Admission only — the situation a
    /// reflection records still never reads `kind`.
    pub fn admitted_by_default(&self) -> bool {
        // One home for the rule, the one the corpus readers already use.
        crate::runlog::Scan::default().admits(self)
    }
}

/// Split a session listing into what a content reader takes by default and
/// how many it passed over ([`SessionMeta::admitted_by_default`]). One
/// function for `reflect` and `distill`, so the rule they apply is the one
/// this file tests.
pub fn split_admitted<T>(sessions: Vec<(SessionMeta, T)>) -> (Vec<(SessionMeta, T)>, usize) {
    let total = sessions.len();
    let admitted: Vec<_> = sessions
        .into_iter()
        .filter(|(meta, _)| meta.admitted_by_default())
        .collect();
    let skipped = total - admitted.len();
    (admitted, skipped)
}

#[derive(Clone)]
pub struct Session {
    pub meta: SessionMeta,
    pub path: PathBuf,
}

/// A transcript read once: see [`Session::read`].
pub struct Transcript {
    pub chat_memory: Option<ChatMemoryMarker>,
    goal_context_initial_run: bool,
    pub meta: SessionMeta,
    pub convo: Conversation,
    /// Every note a run was sent, as recorded (`Record::Notes`), in order:
    /// a persona's guidance, a spoken turn's voice note, and the calendar
    /// reference the loop sends beside the history rather than in it
    /// (`Agent::now_notes`). What a run read that its messages do not hold,
    /// for the readers that need it as evidence — `eval::grounding_evidence`'s
    /// date; `mismatch::validate_transcript` reads it too, for any brief.
    pub notes: Vec<String>,
    /// Every `RunConfig` recorded, in order. The first is the run the session
    /// began under; a `/model` switch appends another.
    pub configs: Vec<RunConfig>,
    /// How many messages preceded each entry of `configs` in the *loaded*
    /// list — parallel to it, and what [`Transcript::config_covering`] reads.
    /// A front-end writes a `Config` at run start, before the run's own
    /// messages, so the config in effect at message `i` is the last one with
    /// a position at or below `i`. A *summarising* `Rewrite` clamps every
    /// earlier position to zero: the rewritten head's original indices are
    /// claims about a list that no longer exists, and the config in flight
    /// at the rewrite — the last of the clamped ones — is the honest answer
    /// for it (messages the rewrite kept from *earlier attaches* were
    /// genuinely recorded under older configs, but those turns are exactly
    /// the "not comparable" case `run_configs`'s own doc names, and the
    /// replay fidelity caveat is the place that says so). A *truncating*
    /// rewrite — the failed-turn rollback, whose new list is a strict prefix
    /// of the one in hand — rewrites nothing, so its positions stay exact;
    /// see the `Rewrite` arm in [`Session::read`].
    pub config_positions: Vec<usize>,
    /// Every run's outcome, in order, and the message count when each was
    /// written — `config_positions`' shape, for the same reason: a per-run
    /// fact (this run was stopped) has to be placed among the messages to
    /// say what followed it (a re-prompt, or nothing). `episode` is the fold
    /// of these. Repaired by the `Rewrite` arm the way `config_positions`
    /// is, with one difference in the summarising case: a config position
    /// falls back to zero because the config in flight is still a fair
    /// answer for the rewritten head, but an outcome's *place* among
    /// messages that no longer exist has no fair answer — so it becomes
    /// `None`, and a reader placing stops skips it rather than searching a
    /// list the stop was never in (found on review: the old positions read
    /// every pre-compaction stop as an abandonment cited past the end).
    pub outcomes: Vec<RunStats>,
    /// Notes a late delivery left for the next run (`Record::PendingNote`)
    /// that no run has taken yet: those recorded after the last outcome.
    pub pending_notes: Vec<String>,
    pub outcome_positions: Vec<Option<usize>>,
    /// Every `GoalAnchor` record, in order, with the message count when it
    /// was written — the anchor each `record_run` ended on, placed among the
    /// messages the way `outcome_positions` places outcomes and repaired by
    /// the same `Rewrite` rule (clamped in place, `None` where a summarising
    /// compaction removed its place). Kept apart from `outcomes` because
    /// `record_run` writes one for every run, a failed one included, where
    /// the task and trigger front-ends record no outcome for a run that
    /// errored — so this, not the outcome list, says which run a message
    /// belongs to. [`Transcript::anchor_covering`] reads it.
    pub anchors: Vec<(Option<usize>, Option<crate::goal::GoalRef>)>,
    /// Below this index no `GoalAnchor` record says which anchor was in
    /// force, and [`Transcript::anchor_covering`] answers `None`. Two
    /// things raise it, both found on review of #335:
    ///
    /// - **A summarising `Rewrite`**, to the length it left: every message
    ///   below is the rebuilt head or a tail carried through the compaction,
    ///   whose run's record lost its place. Clearing those positions is not
    ///   enough, since a later run's record keeps its place and a search
    ///   skipping the placeless ones would read it back onto the tail.
    /// - **An outcome with no `GoalAnchor` record since the previous one**,
    ///   to that outcome's place: `record_run` writes the anchor before
    ///   every `record_outcome`, so such a run predates the record, and a
    ///   later record — `run::seed_goal_anchor`'s, written *before* the run
    ///   it seeds, on a `--resume --goal` — would otherwise be read back
    ///   onto it. (A transcript from before outcomes were recorded has
    ///   neither record, and a seed on resuming one is the named residue.)
    ///
    /// Clamped, like every position, by a truncating rewrite. Zero when
    /// neither happened.
    pub anchor_floor: usize,
    /// Every recorded outcome, folded into the episode the session describes.
    pub episode: Option<RunStats>,
    /// The taint checkpoints, positioned against the loaded messages — the
    /// same structure [`Session::taint_timeline`] builds from a second full
    /// read, carried here because this pass already walked every record.
    /// `mecha distill` paid four complete read-and-parse passes per session
    /// (`load`, `taint_timeline`, then `for_session`'s own `read` *and*
    /// `taint_timeline`) for questions this one walk answers together.
    pub taint_timeline: TaintTimeline,
}

impl Transcript {
    /// Conservative appraisal coverage: dynamic context preceded the very first
    /// ordinary run and no clear has introduced another evidence epoch.
    pub fn goal_context_covers_initial_run(&self) -> bool {
        self.goal_context_initial_run && !self.convo.goal_context.has_cleared()
    }
    pub fn has_dynamic_goal_context(&self) -> bool {
        !self.convo.goal_context.versions().is_empty()
    }

    /// The run config in effect at message `message_index` of the loaded
    /// list, or `None` for a transcript recorded before configs were kept.
    ///
    /// This is what a replay driver should ask, not `configs.first()`:
    /// resuming under different flags is a normal thing to do, and replaying
    /// a later attach's turns under the first attach's system prompt and
    /// tool list diverges for reasons that say nothing about those turns —
    /// which a counterfactual reader then mistakes for evidence.
    pub fn config_covering(&self, message_index: usize) -> Option<&RunConfig> {
        self.config_positions
            .iter()
            .zip(&self.configs)
            .rfind(|(pos, _)| **pos <= message_index)
            .map(|(_, cfg)| cfg)
    }

    /// The goal anchor in force at message `message_index`, as far as the
    /// record can say: the anchor the run holding that message ended on —
    /// the first `GoalAnchor` record written after it, since `record_run`
    /// writes one after every run's messages, a failed run's included — and
    /// only when nothing in that run could have set it *after* the message.
    /// The other writer, `run::seed_goal_anchor`, writes one *before* the
    /// run it seeds; at that place the previous run's own record comes
    /// first, and a run from before the record sits below
    /// [`Transcript::anchor_floor`], so a seed is never read back.
    ///
    /// The recorded anchor is the run's final value: an `ask_user` carrying
    /// a goal pointer that the owner answers moves it mid-run
    /// (`tool::ask`), and the record has no finer grain. So a run that
    /// holds such a call after the message (or in the assistant turn the
    /// message answers) says nothing about what was in force at it, and the
    /// answer is `None` — absent, never a goal named later. One before it is
    /// the plan-or-question source's to name (`appraisal::goal_at`), and a
    /// run's starting anchor is the harness's seed or the one carried from
    /// the conversation, so the final value is the one in force.
    ///
    /// `None` also when the run's record names no anchor, when no record
    /// covers the message (a run in flight, or a message below
    /// [`Transcript::anchor_floor`]: a run from before the record, or the
    /// rebuilt head and the tail a summarising compaction carried, whose
    /// run's record lost its place), never a later anchor read back onto it.
    pub fn anchor_covering(&self, message_index: usize) -> Option<&crate::goal::GoalRef> {
        if message_index < self.anchor_floor {
            return None;
        }
        let (end, anchor) = self
            .anchors
            .iter()
            .find_map(|(end, a)| end.filter(|end| *end > message_index).map(|end| (end, a)))?;
        let anchor = anchor.as_ref()?;
        let messages = &self.convo.messages;
        let after = messages.get(message_index.saturating_sub(1)..end.min(messages.len()))?;
        let re_anchored = crate::tool::ask::AskUserTool::goals_named(after)
            .iter()
            .any(|h| h.serves.is_some());
        (!re_anchored).then_some(anchor)
    }
}

/// Every `Record::Outcome` in a transcript, in order.
fn outcomes_in(text: &str) -> impl Iterator<Item = RunStats> + '_ {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| match serde_json::from_str(l) {
            Ok(Record::Outcome(s)) => Some(s),
            _ => None,
        })
}

impl Session {
    /// Where transcripts live: `~/.mecha/sessions`, or `$MECHA_SESSION_DIR`.
    pub fn default_dir() -> Result<PathBuf> {
        if let Ok(dir) = std::env::var("MECHA_SESSION_DIR") {
            return Ok(PathBuf::from(dir));
        }
        Ok(crate::work::mecha_home()?.join("sessions"))
    }

    pub fn create(dir: &Path, mut meta: SessionMeta) -> Result<Self> {
        crate::create_private_dir(dir)
            .with_context(|| format!("creating session directory {}", dir.display()))?;
        // The one override, applied where every front-end's write passes so
        // none can forget it. `None` stays `None`: an unknown surface under
        // the override is still a test, which is what the variable asserts.
        meta.kind = SessionKind::test_override().or(meta.kind);
        let path = dir.join(format!("{}.jsonl", meta.id));
        let session = Session {
            meta: meta.clone(),
            path,
        };
        session.append(&Record::Meta(meta))?;
        Ok(session)
    }

    pub fn new_id() -> String {
        // Sortable by name, and still unique when two runs start in the same
        // second.
        format!(
            "{}-{}",
            Utc::now().format("%Y%m%dT%H%M%S"),
            &uuid::Uuid::new_v4().to_string()[..8]
        )
    }

    pub fn append(&self, record: &Record) -> Result<()> {
        use std::io::Write;
        // **A transcript the owner deleted stays deleted.** Only the header
        // may create the file; any later record finding it gone means a
        // forget (`crate::forget`) ran while this writer still held the
        // session, and `create(true)` would quietly start a headless copy of
        // the rest of the conversation — invisible to every listing, and
        // exactly the trace the owner asked to be rid of.
        anyhow::ensure!(
            matches!(record, Record::Meta(_)) || self.path.exists(),
            "session {} was deleted; nothing more is recorded for it",
            self.meta.id
        );
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .with_context(|| format!("opening {}", self.path.display()))?;
        // One write, record and newline together. `writeln!` issues the body
        // and the "\n" as separate writes, and O_APPEND makes each write
        // atomic, not the pair: two writers on one session (a turn and the
        // titler, or a spoken direction) could interleave `{A}{B}\n\n`, and
        // both records would be lost to the parser.
        let line = encode_record_line(record)?;
        file.write_all(&line)
            .with_context(|| format!("writing {}", self.path.display()))?;
        Ok(())
    }

    pub fn append_messages(&self, messages: &[Message]) -> Result<()> {
        for m in messages {
            self.append(&Record::Message(m.clone()))?;
        }
        Ok(())
    }

    /// Record what a run did to the conversation, given the messages it
    /// started from.
    ///
    /// `before` must be what the file already holds — every front-end has
    /// appended the opening user message (and, resumed, the loaded history)
    /// before the run starts. The walk visits every state the run's rewrites
    /// replaced ([`Conversation::rewritten`]) and then the final one, so a
    /// run long enough to compact *itself* still gets its whole head into
    /// the file: each pre-rewrite snapshot extends the previous recorded
    /// state append-only (its cheap tail append), and each post-rewrite
    /// state lands as the [`Record::Rewrite`] the next transition writes.
    /// The signature takes the conversation rather than a message slice so a
    /// caller cannot record the destination while skipping the journey.
    ///
    /// [`Conversation::rewritten`]: crate::agent::Conversation
    pub fn record_run(&self, before: &[Message], convo: &Conversation) -> Result<()> {
        let mut sink = self;
        record_run_messages_and_metadata(
            &mut sink,
            &self.meta.id,
            before,
            convo,
            |session, record| session.append(record),
            |session, before| {
                Ok(Session::read(&session.path).is_ok_and(|t| t.convo.messages == before))
            },
        )?;
        self.record_programs(convo)
    }

    /// Record a change a front-end made to the messages before its run
    /// starts, given what the file already holds: one step of
    /// [`Session::record_run`]'s walk, with none of the run's metadata.
    ///
    /// For a seed folded into a tail the file already has (`tasks work`'s
    /// continuing seeds): an appended message a door can write itself, but
    /// an edit in place has to land as the extension or rewrite it is, and
    /// waiting for the run's own recording loses it when the run is killed
    /// first (review of #945). The caller's snapshot for the run is then
    /// `after`.
    pub fn record_messages(&self, before: &[Message], after: &[Message]) -> Result<()> {
        let mut sink = self;
        record_transition(
            &mut sink,
            before,
            after,
            &mut |session: &mut &Session, record: &Record| session.append(record),
            &mut |session: &mut &Session, before: &[Message]| {
                Ok(Session::read(&session.path).is_ok_and(|t| t.convo.messages == before))
            },
        )
    }

    /// What this run's programs read (`Record::Program`): each call's bytes
    /// stored once in the session's blob directory, then one record of the
    /// calls pointing into it. Nothing when the run ran no program.
    ///
    /// **A blob that cannot be stored fails no recording.** Its call is
    /// written with no address, which loads as `Bytes::Missing` — ungrounded
    /// by name, never an empty result — and the failure is warned. Failing
    /// `record_run` instead took the records its callers write after it with
    /// it: `Record::Taint`, whose absence resumes a run that read a
    /// stranger's text with both interlock legs clear, and the run's outcome
    /// (review of #784). Only a failure of the session file itself fails here.
    fn record_programs(&self, convo: &Conversation) -> Result<()> {
        let fresh = convo
            .program_calls
            .get(convo.program_calls_from..)
            .unwrap_or_default();
        if fresh.is_empty() {
            return Ok(());
        }
        let store = crate::tool::code::record::Store::default_root();
        let mut unstored = (0usize, None);
        let mut calls = Vec::with_capacity(fresh.len());
        for call in fresh {
            let mut call = call.clone();
            if let Some(text) = call.text() {
                let put = match &store {
                    Ok(s) => s.put(&self.meta.id, text),
                    Err(e) => Err(anyhow::anyhow!("the program store cannot be found: {e:#}")),
                };
                match put {
                    Ok(blob) => call.blob = Some(blob),
                    Err(e) => {
                        unstored.0 += 1;
                        unstored.1.get_or_insert_with(|| format!("{e:#}"));
                    }
                }
            } else {
                // Let go in the run, past `record::RETAINED_BYTES`.
                unstored.0 += 1;
                unstored.1.get_or_insert_with(|| {
                    "its bytes were let go past the conversation's retained ceiling".into()
                });
            }
            calls.push(call);
        }
        if let (n @ 1.., Some(error)) = unstored {
            tracing::warn!(
                session = %self.meta.id,
                unstored = n,
                %error,
                "program reads recorded without their bytes: they ground nothing"
            );
        }
        self.append(&Record::Program { calls })
    }

    /// Record the conversation's grants now, between runs — an owner's
    /// `/grant` or `/revoke`. `Record::Grants` is last-wins, so this is the
    /// set until the next one; without it a revoke followed by a quit came
    /// back on resume, because only a run wrote the record.
    pub fn record_grants(&self, grants: &[crate::grant::Grant]) -> Result<()> {
        self.append(&Record::Grants {
            grants: grants.to_vec(),
        })
    }

    /// Record how the run went, beside what it said.
    ///
    /// Separate from [`record_run`] rather than folded into it, because the
    /// two answer to different failures: a run that errored mid-flight still
    /// has messages worth keeping and no outcome to describe, and a caller
    /// that has an outcome always has it *after* the transcript is safe.
    /// Deliberately takes the whole outcome rather than the fields, so a new
    /// counter reaches every front-end by upgrading rather than by
    /// remembering to thread it through six call sites.
    ///
    /// [`record_run`]: Session::record_run
    pub fn record_outcome(&self, outcome: &crate::agent::RunOutcome) -> Result<()> {
        self.append(&outcome_record(outcome))
    }

    /// Record that the run came back as an error: its class, and whether the
    /// failed turn is on file. The host's error path calls this after
    /// [`record_run`] and before it appends the taint: the memory recorder
    /// reads a turn as settled only when the taint is its last record.
    ///
    /// Takes the class ([`RunErrorClass::of`]) and never the error, so no
    /// host can hand it the text. That stays on the surface that showed it.
    ///
    /// [`record_run`]: Session::record_run
    pub fn record_run_error(&self, class: RunErrorClass, turn: FailedTurn) -> Result<()> {
        self.append(&Record::RunError {
            class,
            rolled_back: turn == FailedTurn::RolledBack,
            ended_at: Some(Utc::now()),
        })
    }

    /// Every outcome recorded in a transcript, in order, with the model and
    /// provider that were in effect when it was written.
    ///
    /// Not the session header: the TUI can switch model mid-session and
    /// records a `Config` when it does, so attributing every run to the
    /// header would credit the second model's work to the first — and defeat
    /// the per-model split in exactly the case where blending actually
    /// happens. Falls back to the header when no `Config` precedes the row,
    /// which is what an older transcript looks like.
    pub fn outcomes_attributed(path: &Path) -> Result<Vec<(String, String, RunStats)>> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut provider = String::new();
        let mut model = String::new();
        let mut out = Vec::new();
        let mut late = Vec::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str(line) {
                Ok(Record::LateFailure { run, .. }) => late.push(run),
                Ok(Record::Meta(meta)) => {
                    provider = meta.provider;
                    model = meta.model;
                }
                Ok(Record::Config(cfg)) => {
                    provider = cfg.provider;
                    model = cfg.model;
                }
                Ok(Record::Outcome(stats)) => out.push((provider.clone(), model.clone(), stats)),
                _ => {}
            }
        }
        add_late_failures(&mut out, &late, |row| &mut row.2);
        Ok(out)
    }

    /// Every outcome recorded in a transcript, in order.
    ///
    /// One per run, so a resumed session has several. Malformed lines are
    /// skipped rather than fatal, like every other reader here: a torn line
    /// is the store's problem and must not cost the rows around it.
    pub fn outcomes(path: &Path) -> Result<Vec<RunStats>> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut out = Vec::new();
        let mut late = Vec::new();
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str(l) {
                Ok(Record::Outcome(s)) => out.push(s),
                Ok(Record::LateFailure { run, .. }) => late.push(run),
                _ => {}
            }
        }
        add_late_failures(&mut out, &late, |s| s);
        Ok(out)
    }

    /// Every spoken direction recorded in a transcript, in file order —
    /// which is not reply order (`SpokenDirection` is joined by `turn`).
    /// Malformed lines are skipped, as [`outcomes`](Session::outcomes) skips
    /// them. Read by Listen, which speaks a reply with the directions it was
    /// already given rather than asking again.
    pub fn spoken_directions(path: &Path) -> Result<Vec<crate::voice_direction::SpokenDirection>> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(text
            .lines()
            // A cheap test before the parse: a transcript is mostly messages.
            .filter(|l| l.contains("\"spoken_direction\""))
            .filter_map(|l| match serde_json::from_str(l) {
                Ok(Record::SpokenDirection(d)) => Some(d),
                _ => None,
            })
            .collect())
    }

    /// Every outcome a session recorded, folded into the episode it describes.
    ///
    /// `last_outcome` answers a different question — how the session *ended* —
    /// and using it as an episode's stats is a unit mismatch: a resumed chat
    /// records one row per run, while anything replaying the session drives
    /// every recorded user turn and folds all of them.
    pub fn episode_stats(path: &Path) -> Result<Option<RunStats>> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(RunStats::fold(outcomes_in(&text)))
    }

    /// The most recent outcome, without parsing the transcript that precedes
    /// it.
    ///
    /// [`outcomes`](Session::outcomes) reads every line because it answers
    /// "how did each run on this session go" — right for the corpus, and
    /// wrong for a display asking only where a session stands *now*. A
    /// transcript is mostly messages and an outcome is appended last, so
    /// scanning backwards finds it in one parse instead of thousands.
    ///
    /// `Ok(None)` means the transcript held no outcome at all, which is a
    /// third answer and not a failure: a run that never got as far as
    /// recording one, or a session written before the record existed.
    /// Callers must not fold it into either success or failure.
    ///
    /// Still one reader of the record format — this lives beside `outcomes`
    /// rather than in a caller, so a change to `Record` cannot leave a
    /// second, private parser behind; and it is
    /// [`last_outcome_and_taint`](Self::last_outcome_and_taint)'s own read,
    /// so the two cannot come to disagree about which outcome is last.
    pub fn last_outcome(path: &Path) -> Result<Option<RunStats>> {
        Ok(Self::last_outcome_and_taint(path)?.0)
    }

    /// [`last_outcome`](Self::last_outcome) and the conversation's recorded
    /// taint, from one read — for a listing that shows how a run ended and
    /// whether outside content was in it (Tasks → Background, the board's
    /// run summary). The taint is every `Record::Taint` checkpoint merged,
    /// [`read`](Self::read)'s rule (taint only grows). `None` when the
    /// transcript records no checkpoint at all, which a reader shows as
    /// unknown, never as clean: a transcript without one is a run that never
    /// got as far as writing it, or one from before the record existed.
    pub fn last_outcome_and_taint(path: &Path) -> Result<(Option<RunStats>, Option<Taint>)> {
        Self::outcome_and_taint(path, None)
    }

    /// A workflow's turn can be followed by more turns in the same chat.
    /// Take the first outcome inside its claim and finish, never an undated
    /// or neighbouring answer. Without a workflow use the board's latest.
    /// Taint still belongs to the whole conversation.
    pub fn outcome_and_taint(
        path: &Path,
        during: Option<(DateTime<Utc>, DateTime<Utc>)>,
    ) -> Result<(Option<RunStats>, Option<Taint>)> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut outcomes = text
            .lines()
            .filter(|line| line.contains("\"outcome\""))
            .filter_map(|line| match serde_json::from_str(line) {
                Ok(Record::Outcome(s)) => Some(s),
                _ => None,
            });
        let outcome = match during {
            Some((start, end)) => {
                outcomes.find(|s| s.ended_at.is_some_and(|at| start <= at && at <= end))
            }
            None => outcomes.next_back(),
        };
        // A substring test before the parse: a transcript is mostly
        // messages, and parsing each one to find the few checkpoints would
        // cost a full deserialization per line on a route that is polled.
        // A line that matches and is not a checkpoint fails the parse and is
        // skipped.
        let mut taint = TaintCheckpoints::default();
        for line in text.lines().filter(|l| l.contains("\"record\":\"taint\"")) {
            if let Ok(Record::Taint(t)) = serde_json::from_str::<Record>(line) {
                taint.record(t);
            }
        }
        Ok((outcome, taint.merged))
    }

    /// The answer of the **first run** recorded in a transcript: the last
    /// non-empty assistant text before the first `Outcome` record.
    ///
    /// For a session a trigger created, that run is the trigger's own; what
    /// the owner and the assistant say there afterwards — a resumed question,
    /// or the owner opening the run's chat and carrying on — is a later run,
    /// and reading the transcript's last answer would show it under the
    /// trigger's name (review of #937). A `Rewrite` before the outcome
    /// replaces what has been seen, as [`Session::read`] does. `None` when no
    /// run finished on file, or the first one said nothing.
    pub fn first_run_answer(path: &Path) -> Result<Option<String>> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let last_said = |messages: &[Message]| {
            messages
                .iter()
                .rev()
                .filter(|m| m.role == crate::message::Role::Assistant)
                .map(|m| m.text())
                .find(|t| !t.trim().is_empty())
        };
        let mut answer: Option<String> = None;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<Record>(line) {
                Ok(Record::Message(m)) if m.role == crate::message::Role::Assistant => {
                    let said = m.text();
                    if !said.trim().is_empty() {
                        answer = Some(said);
                    }
                }
                Ok(Record::Rewrite { messages }) => answer = last_said(&messages),
                Ok(Record::Outcome(_)) => return Ok(answer),
                _ => {}
            }
        }
        Ok(None)
    }

    /// Read a transcript back, taint included.
    ///
    /// Legacy transcripts tolerate unparseable lines, including a truncated
    /// final line after a killed process. Malformed dynamic authority records,
    /// otherwise unparseable history after a dynamic decision, and malformed
    /// memory-marked transcripts refuse loading: skipped state could lose taint
    /// or make incomplete history appear safe to resume or replay.
    /// A valid chat-memory marker additionally refuses ordinary continuation.
    /// Historical non-executing replay uses `read` and recorded answers; it does
    /// not authenticate current memory authority or permit live divergence.
    pub fn load(path: &Path) -> Result<(SessionMeta, Conversation)> {
        let t = Session::read(path)?;
        anyhow::ensure!(
            t.chat_memory.is_none(),
            "memory-attached chat requires chat --dynamic-goals --episodic-memory REQUEST_JSON"
        );
        Ok((t.meta, t.convo))
    }

    /// The full session id a transcript's file holds: `create` names the file
    /// `<id>.jsonl`. For a door that took an id *prefix* and resolved it with
    /// [`find`](Self::find) — every marker names the full id, so a guard asked
    /// with the prefix matches nothing (review of #907).
    pub fn id_of(path: &Path) -> Option<String> {
        path.file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
    }

    /// Everything a reader can want from a transcript, in **one** pass.
    ///
    /// `load`, `run_configs` and `episode_stats` each open the file and walk
    /// every line, so a caller that wants all three pays three reads and three
    /// parses of the same JSONL. That is fine for a one-off and is not fine
    /// for a replay pool, which considered four times the wanted
    /// episode count on every nightly — sixty-four transcripts, hundreds of KB
    /// apiece, read three times each to answer questions one walk can answer
    /// together.
    ///
    /// The three keep their own entry points, because most callers want one
    /// thing and a caller that wants one thing should not have to hold a
    /// header it has no use for. This is the seam for the caller that wants
    /// all of them.
    pub fn read(path: &Path) -> Result<Transcript> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Session::parse(path, &text)
    }

    /// [`Session::read`] over text the caller already read — `path` names
    /// the file in errors only. For a reader that needs a second view of the
    /// *same* bytes ([`Session::messages_ever`]): two reads of a live file
    /// are two snapshots, and a record appraised from one while its
    /// provenance came from the other can be stamped clean over content the
    /// first never saw (found on review of #308).
    pub fn parse(path: &Path, text: &str) -> Result<Transcript> {
        let mut configs = Vec::new();
        let mut config_positions: Vec<usize> = Vec::new();
        let mut outcomes = Vec::new();
        let mut outcome_positions: Vec<Option<usize>> = Vec::new();
        let mut meta = None;
        let mut title = None;
        let mut goal_anchor = None;
        let mut grants: Vec<crate::grant::Grant> = Vec::new();
        let mut anchors: Vec<(Option<usize>, Option<crate::goal::GoalRef>)> = Vec::new();
        let mut anchor_floor = 0usize;
        // Whether a `GoalAnchor` record has been written since the last
        // outcome (or the start): an outcome without one is a run from
        // before the record, and raises `anchor_floor`.
        let mut anchored_since_outcome = false;
        let mut messages = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut taint = Taint::default();
        // Built here with `TaintTimeline::from_records`'s exact state
        // machine (a `Rewrite` drops checkpoints — see that function for
        // why dropping fails closed where clamping under-taints), because
        // this pass already walks every record and a second full read to
        // rebuild the same structure is the multi-read mistake this
        // function exists to end.
        let mut taint_checkpoints: Vec<(usize, Taint)> = Vec::new();
        let mut late_failures = Vec::new();
        let mut pending_notes = Vec::new();
        let mut goal_context = crate::goal_context::GoalContextState::default();
        let mut goal_context_initial_run = false;
        let mut chat_memory: Option<ChatMemoryMarker> = None;
        let mut prior_owner_messages = 0usize;
        let mut prior_run_ambiguous = false;
        for (record_index, line) in text.lines().filter(|l| !l.trim().is_empty()).enumerate() {
            let record = match serde_json::from_str::<Record>(line) {
                Err(error) if malformed_dynamic_record(line) || chat_memory.is_some() => {
                    return Err(error).context("malformed dynamic goal context record");
                }
                Err(error) => lenient_record(line).ok_or(error),
                Ok(record) => Ok(record),
            };
            if chat_memory
                .as_ref()
                .is_some_and(|m| m.protocol == "ordinary-chat-task-start-v1")
            {
                anyhow::ensure!(
                    matches!(&record, Ok(Record::ChatMemory { marker }) if marker.protocol == "ordinary-chat-memory-v4"),
                    "task startup reservation requires exact final marker next"
                );
            }
            match record {
                Ok(Record::Meta(m)) => meta = Some(m),
                Ok(Record::ChatMemory { marker }) => {
                    marker.validate()?;
                    anyhow::ensure!(
                        (chat_memory.is_none()
                            || chat_memory.as_ref().is_some_and(|start| start.protocol
                                == "ordinary-chat-task-start-v1"
                                && marker.protocol == "ordinary-chat-memory-v4"
                                && start.conversation_id == marker.conversation_id
                                && start.authority == marker.authority
                                && record_index == 2))
                            && (marker.protocol != "ordinary-chat-task-start-v1"
                                || record_index == 1)
                            && messages.is_empty()
                            && configs.is_empty()
                            && meta
                                .as_ref()
                                .is_some_and(|m| m.id == marker.conversation_id),
                        "duplicate or misplaced chat memory attachment"
                    );
                    chat_memory = Some(marker);
                }
                Ok(Record::GoalContextDecision { binding, versions }) => {
                    if goal_context.decisions().is_empty() {
                        goal_context_initial_run = !prior_run_ambiguous
                            && prior_owner_messages == 1
                            && binding.run_start();
                    }
                    for version in versions {
                        goal_context.accept_version(version)?;
                    }
                    goal_context.bind(binding)?;
                    taint.private = true;
                }
                Ok(Record::GoalContextClear) => {
                    goal_context.clear();
                    messages.clear();
                    taint = Taint::default();
                    grants.clear();
                    goal_anchor = None;
                    pending_notes.clear();
                    taint_checkpoints.clear();
                    config_positions.fill(0);
                    outcome_positions.fill(None);
                    for (position, _) in &mut anchors {
                        *position = None;
                    }
                    anchor_floor = 0;
                }

                // Last one wins: a conversation is renamed as it grows, and
                // the newest name is the one a person would recognise it by.
                Ok(Record::Title { title: t }) => title = Some(t),
                Ok(Record::Message(m)) => {
                    if goal_context.decisions().is_empty() {
                        if m.role == crate::message::Role::User
                            && !m.harness
                            && m.content.iter().all(|block| {
                                matches!(
                                    block,
                                    crate::message::Block::Text { .. }
                                        | crate::message::Block::Image { .. }
                                )
                            })
                        {
                            prior_owner_messages += 1;
                        } else {
                            prior_run_ambiguous = true;
                        }
                    }
                    messages.push(m);
                }
                // The conversation state as of the rewrite, wholesale. Taint
                // is deliberately not touched: summarising away the text of a
                // hostile page does not un-read it.
                //
                // Two kinds of rewrite reach this arm, and they earn opposite
                // treatment of the positions — found on review, after the
                // failed-turn rollback started writing rewrites too:
                //
                // - **A truncation** (the rolled-back failed turn: the new
                //   list is a strict prefix of the one in hand) rewrites
                //   *nothing* — every surviving message keeps its index, so
                //   every config position at or below the new length is
                //   still exact. Zeroing them here collapsed
                //   `config_covering` onto the newest attach for the whole
                //   head, which made one provider error in a resumed session
                //   reintroduce the replay-under-the-wrong-config divergence
                //   the positional lookup exists to prevent. Positions above
                //   the new length clamp to it: that config's own messages
                //   are gone, and it correctly covers only what a later turn
                //   appends (the attach is still in flight).
                // - **A summarising rewrite** (compaction, eviction) replaces
                //   the head, so old positions are claims about a list that
                //   no longer exists — clamped to zero, the config in flight
                //   covering the rewritten head, per
                //   `Transcript::config_positions`.
                //
                // Taint checkpoints drop in BOTH cases, deliberately, and
                // for a truncation that is a real (safe-direction) cost: the
                // failed turn's trailing `Record::Taint` then covers the
                // whole rolled-back list with the run's *cumulative* taint,
                // so a clean earlier turn in a session that later read a
                // hostile page and failed classifies untrusted. Over-taint,
                // never under — and keeping them would diverge from
                // `TaintTimeline::from_records`, which cannot see message
                // content to tell the two rewrites apart; provenance must
                // not depend on which reader classified it.
                Ok(Record::Rewrite { messages: m }) => {
                    if goal_context.decisions().is_empty() {
                        prior_run_ambiguous = true;
                    }
                    // Positions survive any rewrite that leaves message `i`
                    // meaning message `i`. Three writer families produce
                    // rewrites, and only one shifts indices:
                    //
                    // - **Index-preserving, possibly content-changing**: the
                    //   in-run eviction passes (`evict_superseded_results`,
                    //   `collapse_repeated_failures`, `thin_old_results` —
                    //   all `&mut [Message]`, so length-preserving by type),
                    //   whose recorded list is *at least* as long as the
                    //   messages persisted so far because it carries the
                    //   run's unpersisted tail; and the barge-in fold (same
                    //   length, tail extended). Recognised as `m.len() >=
                    //   messages.len()` — content comparison would wrongly
                    //   fail the eviction case, whose whole point is that
                    //   content changed in place.
                    // - **A truncation** (the rollback's strict prefix):
                    //   shorter, head unchanged.
                    // - **A summarising compaction**: shorter, head
                    //   *replaced* — the one case indices genuinely die.
                    //
                    // A pathological long rewrite could masquerade as
                    // index-preserving; the bias is deliberate, because the
                    // two errors are not symmetric — misreading a
                    // summarising rewrite keeps the *old* positions (the
                    // pre-positional `configs.first()` behaviour, mildly
                    // stale), while misreading an in-place one collapses
                    // every head message onto the newest attach, the exact
                    // divergence `config_covering` exists to prevent.
                    // The shorter case compares the FULL new list, not all
                    // but its last message: the fold shape that needed the
                    // one-short comparison is length-preserving and already
                    // admitted by the `>=` arm, and under-comparing here
                    // made a compaction down to a single message vacuously
                    // "in place" (found on review — `shared == 0` compares
                    // nothing at all).
                    let in_place = m.len() >= messages.len() || messages[..m.len()] == m[..];
                    if in_place {
                        for p in &mut config_positions {
                            *p = (*p).min(m.len());
                        }
                        for p in outcome_positions.iter_mut().flatten() {
                            *p = (*p).min(m.len());
                        }
                        for p in anchors.iter_mut().filter_map(|(p, _)| p.as_mut()) {
                            *p = (*p).min(m.len());
                        }
                        anchor_floor = anchor_floor.min(m.len());
                    } else {
                        config_positions.fill(0);
                        outcome_positions.fill(None);
                        for (p, _) in &mut anchors {
                            *p = None;
                        }
                        anchor_floor = m.len();
                    }
                    messages = m;
                    taint_checkpoints.clear();
                }
                // Folded harness text, onto the last message. Checkpoints
                // that cover the extended message drop, on
                // `TaintTimeline::from_records`' rule (see there).
                Ok(Record::Extend { index, blocks }) => {
                    if index + 1 == messages.len() {
                        messages[index].content.extend(blocks);
                        taint_checkpoints.retain(|(n, _)| *n <= index);
                    } else {
                        tracing::warn!(
                            index,
                            held = messages.len(),
                            "skipping an extension of a message this transcript does not end on"
                        );
                    }
                }
                // Merged rather than replaced: taint only ever grows, and a
                // transcript written by an older build has none at all.
                Ok(Record::Taint(t)) => {
                    taint.merge(t);
                    taint_checkpoints.push((messages.len(), taint));
                }
                // Kept rather than discarded: this is the pass that has them
                // in hand, and the alternative is two more reads of the file
                // it just walked.
                Ok(Record::Config(c)) => {
                    config_positions.push(messages.len());
                    configs.push(c);
                }
                Ok(Record::Outcome(o)) => {
                    if goal_context.decisions().is_empty() {
                        prior_run_ambiguous = true;
                    }
                    if !anchored_since_outcome {
                        anchor_floor = anchor_floor.max(messages.len());
                    }
                    anchored_since_outcome = false;
                    outcome_positions.push(Some(messages.len()));
                    outcomes.push(o);
                    // A run took the notes that were owed it.
                    pending_notes.clear();
                }
                // A late result, onto the message holding its call. The
                // checkpoints covering it drop whether or not it applied —
                // `TaintTimeline::from_records` cannot see ids, and the two
                // readers must agree (see there).
                Ok(Record::LateResult {
                    index,
                    tool_use_id,
                    content,
                    is_error,
                    external,
                }) => {
                    if index < messages.len() {
                        if !crate::agent::apply_late_at(
                            &mut messages[index],
                            &tool_use_id,
                            &content,
                            is_error,
                            external,
                        ) {
                            tracing::warn!(
                                index,
                                %tool_use_id,
                                "skipping a late result for a message that holds no such call"
                            );
                        }
                        taint_checkpoints.retain(|(n, _)| *n <= index);
                    } else {
                        tracing::warn!(
                            index,
                            held = messages.len(),
                            "skipping a late result for a message this transcript does not hold"
                        );
                    }
                }
                Ok(Record::LateFailure { run, .. }) => late_failures.push(run),
                Ok(Record::PendingNote { note }) => pending_notes.push(note),
                // What a run's programs read: never part of the conversation
                // this rebuilds, so never in a model's context. Its reader is
                // `Session::programs_ever`.
                #[cfg(feature = "memory-prototype")]
                Ok(Record::TaskApproval { .. } | Record::TaskRecall { .. }) => {}
                Ok(Record::Program { .. }) => {}
                // Diagnostic: the errored run's messages, if the host kept
                // them, are already above as messages.
                Ok(Record::RunError { .. }) => {}
                Ok(Record::GoalAnchor { goal }) => {
                    anchors.push((Some(messages.len()), goal.clone()));
                    anchored_since_outcome = true;
                    goal_anchor = goal;
                }
                // The last word, not a union: each record is the whole set.
                Ok(Record::Grants { grants: recorded }) => grants = recorded,
                Ok(Record::Summary { .. }) => {}
                // For the corpus, not the conversation: nothing to rebuild.
                Ok(Record::SpokenDirection(_) | Record::Call { .. } | Record::Repeat { .. }) => {}
                // A run's notes are never part of the conversation it rebuilds,
                // but what they carried armed it, and the transcript is how a
                // torn taint record is re-derived (`Taint::arm_for_content`'s
                // reason for reading it). Notes are no longer in the messages,
                // so they arm here by the same rule, from the point they were
                // recorded: a memory note re-arms `private` even after the
                // store it came from is gone.
                //
                // No checkpoint, though. A note is recorded *before* its run,
                // and a checkpoint there would cover the owner's message with
                // the pre-run taint instead of the run's cumulative
                // `Record::Taint` (`Session::taint_timeline`'s ordering rule),
                // under-tainting it and turning a torn transcript's `None`
                // (fail closed) into a clean reading.
                Ok(Record::Notes { notes: sent }) => {
                    taint.arm_for_notes(&sent);
                    notes.extend(sent);
                }
                Err(e) => {
                    // These records carry authority: losing one must never
                    // silently downgrade a new trace to legacy semantics.
                    if chat_memory.is_some() || !goal_context.decisions().is_empty() {
                        return Err(e).context("malformed dynamic goal context record");
                    }
                    prior_run_ambiguous = true;
                    tracing::warn!(error = %e, "skipping malformed transcript line");
                }
            }
        }

        let mut meta = meta.with_context(|| format!("{} has no session header", path.display()))?;
        // A rename recorded later in the file is the current name; the header
        // keeps the created one so `peek_meta` stays a one-line read.
        //
        // **A rename may not change what the session is.** The `task: ` /
        // `voice: ` / `web: ` prefix on the created title is read by
        // `serve::chat`'s `task_withholding`, which is how D6 — the agent may
        // not close its own task — is enforced by absence; a rename that
        // dropped it would hand a resumed delegation back `kg_task_update`.
        // Enforced here rather than trusted to every writer, because there is
        // one reader and there will be more writers.
        if let Some(t) = title.filter(|t| Self::keeps_kind(meta.title.as_deref(), t)) {
            meta.title = Some(t);
        }
        Ok(Transcript {
            chat_memory,
            goal_context_initial_run,
            meta,
            notes,
            convo: Conversation {
                goal_context,
                goal_anchor,
                grants: crate::grant::readmit(grants),
                ..Conversation::resumed(messages, taint)
            },
            configs,
            config_positions,
            episode: {
                add_late_failures(&mut outcomes, &late_failures, |s| s);
                RunStats::fold(outcomes.iter().cloned())
            },
            outcomes,
            pending_notes,
            outcome_positions,
            anchors,
            anchor_floor,
            taint_timeline: TaintTimeline {
                checkpoints: taint_checkpoints,
            },
        })
    }

    /// Does a rename leave the session the same *kind* of session?
    ///
    /// The kind is the `<word>: ` prefix the title was created with. A rename
    /// must carry it; one that does not is dropped rather than applied, and
    /// the session keeps the name it had. Fail-closed in the direction that
    /// matters: an ignored rename costs a stale label, where an applied one
    /// can cost a withheld tool.
    ///
    /// A created title with no prefix at all constrains nothing — there is no
    /// kind to preserve, and every prefix in use today is written by this
    /// crate's own callers.
    ///
    /// Public because [`Session::read`] is not the only reader of a rename:
    /// a listing that scans for the newest `Title` without loading the
    /// transcript has to apply the same rule, or the drawer shows a name the
    /// session does not have.
    pub fn keeps_kind(created: Option<&str>, renamed: &str) -> bool {
        match created.and_then(|c| c.split_once(": ")) {
            Some((kind, _)) => renamed.starts_with(&format!("{kind}: ")),
            None => true,
        }
    }

    /// Every message the conversation ever contained, in first-seen order.
    ///
    /// `Message` records are the append-only common case. A `Rewrite` record is a
    /// compaction (or eviction, or thinning) replacing the list in place — for
    /// *loading* a session the replacement is the truth, but for a reader asking what the conversation ever held the whole
    /// point is what the replacement dropped, so its messages are unioned in
    /// rather than substituted: anything new (the summary, an edited result)
    /// joins the corpus, anything already seen is skipped. Malformed lines are
    /// skipped for this search-only view, including a truncated final line after
    /// a killed process. Unlike [`crate::session::Session::load`], this function
    /// does not establish that the transcript is safe to resume or replay.
    pub fn messages_ever(transcript: &str) -> Vec<Message> {
        Self::messages_ever_by_line(transcript, |_, _| {})
    }

    /// Report the byte start of each line and the message count after it.
    /// A reader that resumes by line must use the same union as its pointers.
    pub(crate) fn messages_ever_by_line(
        transcript: &str,
        mut after_line: impl FnMut(usize, usize),
    ) -> Vec<Message> {
        let mut seen = HashSet::new();
        let mut all = Vec::new();
        // The role of the last message on file, for an extension: its blocks
        // are admitted as a message of their own, so they are searchable
        // without admitting the owner's words a second time.
        let mut last_role = None;
        let mut admit = |m: Message, all: &mut Vec<Message>| {
            // Equality via the serialized form: `Message` is `PartialEq` but not
            // `Hash`, and the serialization is already the file's own currency.
            if let Ok(key) = serde_json::to_string(&m) {
                if seen.insert(key) {
                    all.push(m);
                }
            }
        };
        let mut offset = 0;
        for raw in transcript.split_inclusive('\n') {
            let start = offset;
            offset += raw.len();
            let Some(line) = raw.lines().next().filter(|l| !l.trim().is_empty()) else {
                continue;
            };
            // Line by line, after the offset is taken: hiding a key shortens
            // the text, and a reader resumes at a byte of the raw file.
            let line = redact_edit_keys(line);
            let line = line.as_ref();
            match serde_json::from_str::<Record>(line).or_else(|e| lenient_record(line).ok_or(e)) {
                Ok(Record::Message(m)) => {
                    last_role = Some(m.role);
                    admit(m, &mut all)
                }
                Ok(Record::Rewrite { messages }) => {
                    last_role = messages.last().map(|m| m.role);
                    for m in messages {
                        admit(m, &mut all);
                    }
                }
                Ok(Record::Extend { blocks, .. }) => {
                    if let Some(role) = last_role {
                        admit(
                            Message {
                                harness: false,
                                plan_results: Vec::new(),
                                planning: None,
                                tool_provenance: Default::default(),
                                role,
                                content: blocks,
                            },
                            &mut all,
                        );
                    }
                }
                Ok(Record::Call { .. } | Record::Repeat { .. }) => {}
                Ok(_) => {}
                Err(e) => tracing::debug!(error = %e, "skipping malformed transcript line"),
            }
            after_line(start, all.len());
        }
        all
    }

    /// Every program call the transcript recorded (`Record::Program`), in
    /// record order, once each — [`Session::messages_ever`]'s sibling for the
    /// grounding walk's second source (`CODE-MODE-DESIGN.md` §7). The bytes
    /// are not loaded: `tool::code::record::ever` loads them from the
    /// session's store. Once each by the subagent call it came up through and
    /// its own id, since a child's ids are minted by the child's run and only
    /// the pair is unique. Malformed lines are skipped as `messages_ever`
    /// skips them.
    pub fn programs_ever(transcript: &str) -> Vec<crate::tool::code::record::ProgramCall> {
        let mut seen = HashSet::new();
        let mut all = Vec::new();
        for line in transcript.lines().filter(|l| !l.trim().is_empty()) {
            // Only a line that names the record is parsed whole: a long
            // session's messages are most of its bytes.
            if !line.contains(r#""record":"program""#) {
                continue;
            }
            if let Ok(Record::Program { calls }) = serde_json::from_str::<Record>(line) {
                for call in calls {
                    let key = (call.under.as_ref().map(|u| u.call.clone()), call.id.clone());
                    if seen.insert(key) {
                        all.push(call);
                    }
                }
            }
        }
        all
    }

    /// [`Session::messages_ever`] as it stood when `target` was recorded:
    /// what the conversation had held before it, including whatever a later
    /// compaction dropped, evicted or thinned. `target` is a message of the
    /// loaded list; the record it came from is the one `message` record equal
    /// to it, or to it less blocks an extension folded in afterwards.
    ///
    /// `None` unless exactly one record is: a repeated message (two "no"s)
    /// or one a rewrite changed since cannot be placed, and a caller must
    /// treat that as unreadable rather than cut at a guess — a cut too early
    /// hides what the run had read, which is the fail-open direction for D3.
    pub fn messages_ever_before(transcript: &str, target: &Message) -> Option<Vec<Message>> {
        let recorded_as = |m: &Message| {
            !m.content.is_empty()
                && m.content.len() <= target.content.len()
                && *m
                    == Message {
                        content: target.content[..m.content.len()].to_vec(),
                        ..target.clone()
                    }
        };
        let mut offset = 0usize;
        let mut found = None;
        for line in transcript.split_inclusive('\n') {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                if let Some(Record::Message(m)) = serde_json::from_str::<Record>(trimmed)
                    .ok()
                    .or_else(|| lenient_record(trimmed))
                {
                    if recorded_as(&m) {
                        if found.is_some() {
                            return None;
                        }
                        found = Some(offset);
                    }
                }
            }
            offset += line.len();
        }
        found.map(|at| Session::messages_ever(&transcript[..at]))
    }

    /// The taint checkpoints of a transcript, positioned against its messages.
    ///
    /// Every front-end appends a `Record::Taint` checkpoint *after* the
    /// messages of the run it describes, so the checkpoint that covers a
    /// message is the first one written after it — and by then the taint of
    /// everything earlier in that run, hostile fetches included, has merged
    /// in. That ordering is what makes [`TaintTimeline::covering`] safe to
    /// gate on: it can over-taint a message (a fetch later in the same run
    /// counts against it), never under-taint one.
    pub fn taint_timeline(path: &Path) -> Result<TaintTimeline> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(TaintTimeline::from_records(
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .filter_map(|l| serde_json::from_str::<Record>(l).ok()),
        ))
    }

    /// The taint each `tool_use` of a transcript was written under, by its
    /// id: the conversation's merged taint at the first checkpoint written
    /// after the message that holds the call, in the file's own order.
    ///
    /// [`TaintTimeline::covering`] answers by position in the message list a
    /// load would rebuild, which a rewrite restarts. A reader of
    /// [`Self::messages_ever`] holds messages a rewrite dropped and has no
    /// such position, so this one walks the lines. It errs the same way: a
    /// call is covered by its own run's checkpoint, so outside content that
    /// arrived later in that run counts against it, and content that
    /// arrived in a later run does not.
    ///
    /// `None` is unknown, and unknown is never clean: no checkpoint follows
    /// the call before the file ends or the owner clears the conversation,
    /// or a line that cannot be read sits between the two (it may have been
    /// the checkpoint), or the id names calls whose answers differ. An id
    /// that is absent was never seen and is unknown too.
    ///
    /// `Extend` and `LateResult` records are not read, where the timeline
    /// drops the checkpoints they touch. The timeline is asked what a
    /// message holds now; this is asked what the model had read when it
    /// wrote the call, and content folded into an earlier message later
    /// was not before it then.
    pub fn taint_of_calls(transcript: &str) -> std::collections::BTreeMap<String, Option<Taint>> {
        fn ids(m: &Message) -> impl Iterator<Item = &String> {
            m.content.iter().filter_map(|b| match b {
                crate::message::Block::ToolUse { id, .. } => Some(id),
                _ => None,
            })
        }
        let mut covered: std::collections::BTreeMap<String, Option<Taint>> =
            std::collections::BTreeMap::new();
        // Calls no checkpoint has followed yet.
        let mut waiting: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        // Ids every message so far has held, so a rewrite that carries a
        // call forward is told from a call written after it.
        let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut merged = Taint::default();
        let mut unreadable = false;
        for line in transcript.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<Record>(line).or_else(|e| lenient_record(line).ok_or(e)) {
                Ok(Record::Message(m)) => {
                    for id in ids(&m) {
                        seen.insert(id.clone());
                        waiting.insert(id.clone());
                    }
                }
                // A rewrite holds messages already on file, and a call it
                // carries forward keeps the answer its own run gave it. One
                // it holds that no message did waits like any other.
                Ok(Record::Rewrite { messages }) => {
                    for id in messages.iter().flat_map(ids) {
                        if seen.insert(id.clone()) {
                            waiting.insert(id.clone());
                        }
                    }
                }
                // A call the clear found uncovered was written in a run
                // whose checkpoint never landed, and what that run had
                // read is what the clear discarded: the next epoch's
                // taint cannot answer for it.
                Ok(Record::GoalContextClear) => {
                    for id in std::mem::take(&mut waiting) {
                        covered.insert(id, None);
                    }
                    merged = Taint::default();
                }
                Ok(Record::Taint(t)) => {
                    merged.merge(t);
                    let answer = (!unreadable).then_some(merged);
                    for id in std::mem::take(&mut waiting) {
                        covered
                            .entry(id)
                            .and_modify(|had| {
                                if *had != answer {
                                    *had = None;
                                }
                            })
                            .or_insert(answer);
                    }
                }
                Ok(_) => {}
                // It may have been a checkpoint, and nothing after it can
                // say what it held.
                Err(_) => unreadable = true,
            }
        }
        for id in waiting {
            covered.insert(id, None);
        }
        covered
    }

    /// Every run configuration of a transcript, read line by line without
    /// holding the file — the reader for a pass that reports on the whole
    /// store, where [`Self::run_configs`] slurps each transcript. A record
    /// from *any* attach counts: a rule can be minted from the keys of a
    /// resumed run's record (`Transcript::config_covering`), so a reader
    /// that stopped at the first record flagged a rule a run did present
    /// (found on review). Only lines carrying the run record's tag are
    /// parsed. `Err` for a transcript that cannot be opened or whose
    /// run-record line does not parse *with records after it* — torn in
    /// the middle is "could not be read", never "no record"; a torn
    /// trailing line is the residue of a killed process and is tolerated,
    /// as `messages_ever` tolerates it.
    pub fn run_configs_streaming(path: &Path) -> Result<Vec<RunConfig>> {
        use std::io::BufRead;
        let file =
            std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let mut reader = std::io::BufReader::new(file);
        let mut line = String::new();
        let mut out = Vec::new();
        let mut torn: Option<String> = None;
        loop {
            line.clear();
            if reader
                .read_line(&mut line)
                .with_context(|| format!("reading {}", path.display()))?
                == 0
            {
                return Ok(out);
            }
            if line.trim().is_empty() {
                continue;
            }
            if let Some(why) = torn.take() {
                anyhow::bail!(
                    "{}: a line before the last record does not parse: {why}",
                    path.display()
                );
            }
            // Only a line carrying the run record's tag is parsed: every
            // other record is skipped unread, so the walk is a substring
            // scan per line rather than a parse of the whole store — the
            // cost `peek_meta` exists to avoid, and one the TUI pays on a
            // keypress (found on review). A torn line that carries the tag
            // is still "could not be read" when records follow it.
            if !line.contains("\"record\":\"config\"") {
                continue;
            }
            match serde_json::from_str::<Record>(&line) {
                Ok(Record::Config(c)) => out.push(c),
                Ok(_) => {}
                Err(e) => torn = Some(e.to_string()),
            }
        }
    }

    /// Every run configuration in a transcript, in the order the runs happened.
    ///
    /// A replay driver needs this per run rather than per session: resuming
    /// under different flags is a normal thing to do, and the turns before and
    /// after are not comparable. An empty result means a transcript written
    /// before this was recorded — which cannot be replayed faithfully, because
    /// the system prompt and tool list that shaped it are gone.
    pub fn run_configs(path: &Path) -> Result<Vec<RunConfig>> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| match serde_json::from_str::<Record>(l) {
                Ok(Record::Config(c)) => Some(c),
                _ => None,
            })
            .collect())
    }

    /// The header alone, without parsing the rest of the file.
    ///
    /// Listing goes through this rather than [`Session::load`] so `mecha
    /// sessions` stays O(number of sessions) instead of O(total transcript
    /// bytes) — with reflect-on-close recording every interaction, the full
    /// parse re-read the whole store to print one line per file. The header
    /// is the first record `create` writes; a file whose first record is
    /// anything else is not a session this process wrote, and is skipped
    /// exactly as `load`'s no-header error skipped it.
    pub fn peek_meta(path: &Path) -> Option<SessionMeta> {
        match serde_json::from_str::<Record>(&Session::first_line(path)?).ok()? {
            Record::Meta(m) => Some(m),
            _ => None,
        }
    }

    /// The first non-blank line of a file, the header's place.
    fn first_line(path: &Path) -> Option<String> {
        use std::io::BufRead;
        let file = std::fs::File::open(path).ok()?;
        let mut reader = std::io::BufReader::new(file);
        let mut first = String::new();
        loop {
            first.clear();
            if reader.read_line(&mut first).ok()? == 0 {
                return None;
            }
            if !first.trim().is_empty() {
                return Some(first);
            }
        }
    }

    /// [`Session::peek_meta`], and whether the header recorded a `kind` at
    /// all. `SessionMeta::kind` loads as `None` both for a header written
    /// before kinds existed and for a kind this build cannot name; a reader
    /// that must tell those apart (`brief::attempts::walk`: the first is
    /// known not to be a task session, the second may be one) asks here, in
    /// the same read, rather than opening the header twice.
    pub fn peek_header(path: &Path) -> Option<(SessionMeta, bool)> {
        let header: serde_json::Value = serde_json::from_str(&Session::first_line(path)?).ok()?;
        let recorded = header.get("kind").is_some_and(|k| !k.is_null());
        match serde_json::from_value::<Record>(header).ok()? {
            Record::Meta(m) => Some((m, recorded)),
            _ => None,
        }
    }

    /// [`Session::list_counting`], each header with [`Session::peek_header`]'s
    /// answer to whether it recorded a kind.
    pub fn list_headers_counting(dir: &Path) -> Result<(Vec<Header>, usize)> {
        if !dir.exists() {
            return Ok((Vec::new(), 0));
        }
        let marks = Marks::load(dir)?;
        let mut out = Vec::new();
        let mut unreadable = 0usize;
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            match Session::peek_header(&path) {
                Some((mut meta, recorded)) => {
                    marks.apply(&mut meta);
                    out.push((meta, path, recorded))
                }
                None => unreadable += 1,
            }
        }
        out.sort_by_key(|(meta, _, _)| std::cmp::Reverse(meta.created_at));
        Ok((out, unreadable))
    }

    /// The run summaries of a transcript, summed: total usage and turns
    /// across every run the file records. Zero for a transcript that
    /// predates the summary record or died before writing one — an honest
    /// under-count, never a guess.
    pub fn usage_totals(path: &Path) -> Result<(Usage, u32)> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut usage = Usage::default();
        let mut turns = 0u32;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            if let Ok(Record::Summary { usage: u, turns: t }) = serde_json::from_str(line) {
                usage.add(&u);
                turns += t;
            }
        }
        Ok((usage, turns))
    }

    /// Sessions in `dir`, newest first.
    ///
    /// A transcript whose header cannot be read is skipped so the walk
    /// stays best-effort — but skipped is not *forgotten*: callers that
    /// report on the store should use [`Session::list_counting`], because a
    /// store rotting one file at a time is otherwise invisible from every
    /// reader at once ("an unreadable store is a finding, not an empty
    /// queue" — the outbox gets `outbox_unreadable` for exactly this, and
    /// the session store got nothing).
    pub fn list(dir: &Path) -> Result<Vec<(SessionMeta, PathBuf)>> {
        Ok(Session::list_counting(dir)?.0)
    }

    /// [`Session::list`], plus how many `.jsonl` files were skipped because
    /// no header could be read from them — a torn write, a corrupt file, a
    /// permissions hole. The count is the reader's to surface; the walk
    /// itself stays best-effort either way.
    pub fn list_counting(dir: &Path) -> Result<(Vec<(SessionMeta, PathBuf)>, usize)> {
        if !dir.exists() {
            return Ok((Vec::new(), 0));
        }
        // The owner's marks first: a ledger that cannot be read stops the
        // walk, since a session it would have withdrawn would otherwise be
        // read as the owner's own work (`Marks`).
        let marks = Marks::load(dir)?;
        let mut out = Vec::new();
        let mut unreadable = 0usize;
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            match Session::peek_meta(&path) {
                Some(mut meta) => {
                    marks.apply(&mut meta);
                    out.push((meta, path))
                }
                None => unreadable += 1,
            }
        }
        out.sort_by_key(|(meta, _)| std::cmp::Reverse(meta.created_at));
        Ok((out, unreadable))
    }

    /// Find a session by full id or unique prefix.
    pub fn find(dir: &Path, id_prefix: &str) -> Result<PathBuf> {
        let matches: Vec<_> = Session::list(dir)?
            .into_iter()
            .filter(|(m, _)| m.id.starts_with(id_prefix))
            .collect();
        match matches.len() {
            0 => anyhow::bail!("no session matching {id_prefix:?}"),
            1 => Ok(matches.into_iter().next().unwrap().1),
            n => anyhow::bail!("{id_prefix:?} matches {n} sessions; use a longer prefix"),
        }
    }
}

// ─── The owner's marks: a session reclassified after the fact ─────────────

/// What an owner's mark does to a session. A closed set written to an
/// append-only ledger, so a word this build cannot read loads as
/// [`MarkAction::Unknown`] — and is read as a withdrawal, the direction
/// every reader here fails toward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkAction {
    /// Read the session as [`SessionKind::Experiment`] from now on: out of
    /// every reader that admits by kind, and its appraisal and reflections
    /// withdrawn.
    Experiment,
    /// Undo an earlier mark: the session reads as recorded again.
    Unmark,
    /// A word a newer build wrote.
    #[serde(other)]
    Unknown,
}

/// One line of the marks ledger. Only the owner writes one (`mecha sessions
/// mark`, which refuses a run's shell); the transcript itself is never
/// rewritten.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub session_id: String,
    pub action: MarkAction,
    pub at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The owner's marks on sessions, latest per session — ruling 4D
/// (2026-09-28): a model-capability probe run as ordinary chat is not the
/// owner's work, and nothing should learn the owner's goals from it.
///
/// Kept beside the transcripts at `<sessions>/marks/marks.jsonl` — in a
/// subdirectory, because every `*.jsonl` directly in the sessions directory
/// is read as a transcript — so a home with its own `MECHA_SESSION_DIR`
/// carries its own marks.
///
/// **A ledger that cannot be read is an error, never "no marks".** A lost
/// mark hands a probe back to the learner as the owner's own session, so a
/// torn line or an unreadable file stops the listing that would have
/// admitted it, and says which line. That includes `sessions mark` and
/// `unmark`, which find the session through the same listing, so a torn
/// ledger is repaired by hand at the line the error names.
#[derive(Debug, Clone, Default)]
pub struct Marks {
    latest: std::collections::BTreeMap<String, Mark>,
}

impl Marks {
    /// The ledger for the sessions in `sessions_dir`.
    pub fn ledger(sessions_dir: &Path) -> PathBuf {
        sessions_dir.join("marks").join("marks.jsonl")
    }

    /// Every mark on record. A missing ledger is no marks.
    pub fn load(sessions_dir: &Path) -> Result<Marks> {
        let path = Marks::ledger(sessions_dir);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Marks::default()),
            Err(e) => {
                return Err(e).with_context(|| {
                    format!(
                        "reading the session marks at {} — refusing to list sessions a mark \
                         may have withdrawn",
                        path.display()
                    )
                })
            }
        };
        let mut latest = std::collections::BTreeMap::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let mark: Mark = serde_json::from_str(line).with_context(|| {
                format!(
                    "line {} of the session marks at {} cannot be read — refusing to list \
                     sessions a mark may have withdrawn",
                    n + 1,
                    path.display()
                )
            })?;
            latest.insert(mark.session_id.clone(), mark);
        }
        Ok(Marks { latest })
    }

    /// Append one mark, synced before it returns, under `<marks>/.lock` —
    /// the lock `forget` takes to rewrite this ledger when a session is
    /// deleted, so a mark made in that instant is not written to the file
    /// the rewrite replaces and lost (review of #382).
    pub fn append(sessions_dir: &Path, mark: &Mark) -> Result<()> {
        use std::io::Write;
        let path = Marks::ledger(sessions_dir);
        let dir = path.parent().expect("the ledger has a directory");
        crate::create_private_dir(dir).with_context(|| format!("creating {}", dir.display()))?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(".lock"))
            .with_context(|| format!("opening {}", dir.join(".lock").display()))?;
        {
            use std::os::unix::io::AsRawFd;
            // SAFETY: flock on an fd we own, held open until `lock` drops.
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(std::io::Error::last_os_error()).context("locking the marks ledger");
            }
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut line = serde_json::to_string(mark)?;
        line.push('\n');
        file.write_all(line.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        file.sync_data()
            .with_context(|| format!("syncing {}", path.display()))?;
        Ok(())
    }

    /// Whether the owner's latest mark withdraws this session. An unknown
    /// action withdraws it (the type's doc).
    pub fn withdrawn(&self, session_id: &str) -> bool {
        self.latest
            .get(session_id)
            .is_some_and(|m| m.action != MarkAction::Unmark)
    }

    /// Every withdrawn session's id.
    pub fn withdrawn_ids(&self) -> std::collections::BTreeSet<String> {
        self.latest
            .keys()
            .filter(|id| self.withdrawn(id))
            .cloned()
            .collect()
    }

    /// `items` without those from a session a mark withdraws, and how many
    /// went — for a reader that takes a store keyed by session id rather
    /// than a session listing (the reflections `validate` probes with;
    /// review of #382).
    pub fn keep_unmarked<T>(
        &self,
        items: Vec<T>,
        session_of: impl Fn(&T) -> &str,
    ) -> (Vec<T>, usize) {
        let before = items.len();
        let kept: Vec<T> = items
            .into_iter()
            .filter(|i| !self.withdrawn(session_of(i)))
            .collect();
        let dropped = before - kept.len();
        (kept, dropped)
    }

    /// The owner's latest mark on this session, whatever it did.
    pub fn latest(&self, session_id: &str) -> Option<&Mark> {
        self.latest.get(session_id)
    }

    /// Read a withdrawn session's header as an experiment's, so every
    /// reader that admits by kind ([`SessionMeta::admitted_by_default`],
    /// `runlog::Scan::admits`) passes it over with no change of its own.
    pub fn apply(&self, meta: &mut SessionMeta) {
        if self.withdrawn(&meta.id) {
            meta.kind = Some(SessionKind::Experiment);
        }
    }
}

/// One session header as [`Session::list_headers_counting`] lists it: the
/// header, the file, and whether the header recorded a kind at all.
pub type Header = (SessionMeta, PathBuf, bool);

/// Every checkpoint of a session file, merged: taint only rises within a
/// conversation, so a later checkpoint cannot lower an earlier one. A run
/// summary and a step writer both read this. Neither has a clean default.
#[derive(Default)]
pub(crate) struct TaintCheckpoints {
    pub(crate) merged: Option<Taint>,
}

impl TaintCheckpoints {
    pub(crate) fn record(&mut self, checkpoint: Taint) {
        self.merged.get_or_insert_default().merge(checkpoint);
    }
}

/// Provenance of step text across all the sessions that wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepTaint {
    Clean,
    Unknown,
    Outside,
}

impl StepTaint {
    pub fn join(self, other: Self) -> Self {
        self.max(other)
    }

    /// A malformed line could itself have been the last checkpoint. Unlike
    /// the polled run summary we cannot skip it and certify a clean writer.
    pub fn of_session(path: &Path) -> Self {
        use std::io::{BufRead, BufReader};
        let Ok(file) = std::fs::File::open(path) else {
            return Self::Unknown;
        };
        let mut taint = TaintCheckpoints::default();
        for line in BufReader::new(file).lines() {
            let Ok(line) = line else { return Self::Unknown };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Record>(&line) {
                Ok(Record::Taint(t)) => taint.record(t),
                Ok(_) => {}
                // A whole line of a kind this build does not know is the
                // transcript's forward-compatible case, and is skipped. A
                // torn line, or a taint record that will not read, could
                // have been the checkpoint that mattered.
                Err(_) => match serde_json::from_str::<serde_json::Value>(&line) {
                    Ok(serde_json::Value::Object(o))
                        if o.get("record")
                            .and_then(|r| r.as_str())
                            .is_some_and(|r| r != "taint") => {}
                    _ => return Self::Unknown,
                },
            }
        }
        match taint.merged {
            None => Self::Unknown,
            Some(t) if t.untrusted => Self::Outside,
            Some(_) => Self::Clean,
        }
    }
}

/// Where each taint checkpoint sits relative to the messages — built by
/// [`Session::taint_timeline`], consumed by provenance classification in
/// `learning`.
#[derive(Debug, Clone, Default)]
pub struct TaintTimeline {
    /// (messages recorded before this checkpoint, taint merged up to it).
    /// Merged, not raw: within a conversation taint only grows, so each entry
    /// is the union of checkpoints since the last explicit history clear.
    checkpoints: Vec<(usize, Taint)>,
}

impl TaintTimeline {
    pub fn from_records(records: impl IntoIterator<Item = Record>) -> Self {
        let mut checkpoints: Vec<(usize, Taint)> = Vec::new();
        let mut messages = 0usize;
        let mut merged = Taint::default();
        for record in records {
            match record {
                Record::Message(_) => messages += 1,
                // Unlike a rewrite, an explicit clear discards the entire
                // conversation. Match Session::parse: old positions and taint
                // cannot cover the new history, whose indices restart at zero.
                Record::GoalContextClear => {
                    messages = 0;
                    merged = Taint::default();
                    checkpoints.clear();
                }
                // The list was replaced, so every position recorded before it
                // is a claim about a list that no longer exists — drop them.
                // Not clamp: clamping several stale checkpoints onto the new
                // length leaves `covering` resolving to the *first* of them,
                // which is the oldest and smallest taint, and in the record
                // order the front-ends actually write (`Rewrite` then
                // `Taint`, no message between) that under-taints every
                // rewritten message — a compacting run that read a hostile
                // page would classify clean. Dropping fails the right way
                // twice over: `merged` is cumulative, so the checkpoint the
                // run writes after the rewrite carries everything the dropped
                // ones knew and covers the rewritten head with it; and a file
                // torn before that checkpoint leaves the head covered by
                // nothing, which `covering` reports as unknown — never clean.
                Record::Rewrite { messages: m } => {
                    messages = m.len();
                    checkpoints.clear();
                }
                // Blocks folded into message `index` after a checkpoint may
                // have covered it: that checkpoint's claim about the message
                // predates the new blocks, so it drops — the ones before
                // `index` still describe messages that did not change. In
                // the order the doors write (the owner's turn, the run, the
                // extension of that turn, the run's checkpoint), no
                // checkpoint covers `index` yet and nothing drops. An
                // extension that names a message this count does not end on
                // is ignored, as `Session::parse` ignores it. (This reader
                // parses strictly where `parse` falls back to
                // `lenient_record`, so an extension carrying a block kind
                // this build cannot read is skipped here and applied there —
                // the same pre-existing split a `rewrite` with an unknown
                // block has, reachable only from a newer build's records.)
                Record::Extend { index, .. } => {
                    if index + 1 == messages {
                        checkpoints.retain(|(n, _)| *n <= index);
                    }
                }
                // Content changed in message `index` after checkpoints that
                // covered it were written: the same rule as an extension, for
                // any message this count holds. `Session::parse` drops them
                // whether or not the id matched, so the readers agree.
                Record::LateResult { index, .. } => {
                    if index < messages {
                        checkpoints.retain(|(n, _)| *n <= index);
                    }
                }
                Record::Taint(t) => {
                    merged.merge(t);
                    checkpoints.push((messages, merged));
                }
                _ => {}
            }
        }
        TaintTimeline { checkpoints }
    }

    /// The merged taint covering the message at `index`, or `None` when no
    /// checkpoint was written after it — a torn transcript, or one recorded
    /// before taint was. The caller must treat `None` as *unknown*, and
    /// unknown provenance is never clean.
    pub fn covering(&self, index: usize) -> Option<Taint> {
        self.checkpoints
            .iter()
            .find(|(n, _)| *n > index)
            .map(|(_, t)| *t)
    }
}

#[cfg(test)]
mod homeostat_record_tests {
    use super::*;
    use crate::backlog::{Backlog, BacklogDelta, Depth};
    use crate::homeostat::Homeostat;

    /// The snapshot has to reach the record, or rung 3 is a struct nothing
    /// writes. `RunStats` is what replay, the gate and the diagnostician read.
    #[test]
    fn the_conditions_a_run_happened_under_reach_its_record() {
        let bare = || crate::agent::RunOutcome {
            duration_secs: None,
            context_overflows: 0,
            boredom_notices: 0,
            boredom_rungs: None,
            control: None,
            step_escalations_attempted: 0,
            step_escalations_revised: 0,
            step_nulls: 0,
            step_reopens: 0,
            step_completions: 0,
            step_measured: 0,
            goal_anchor: None,
            goal_plan_writes: 0,
            goal_drift_writes: 0,
            goal_unnamed_writes: 0,
            text: String::new(),
            stop_reason: crate::message::StopReason::EndTurn,
            usage: crate::message::Usage::default(),
            turns: 1,
            refusal: None,
            exhausted: false,
            ended_on_failed_call: false,
            tool_calls: Vec::new(),
            malformed_tool_args: 0,
            blocked_sends: 0,
            taint: crate::agent::Taint::default(),
            homeostat: None,
            brief: None,
            resume_cache: None,
            stop_cause: crate::agent::StopCause::Completed,
            compactions: 0,
            usage_complete: true,
            cost_usd: None,
        };
        let mut outcome = bare();
        outcome.homeostat = Some(Homeostat {
            load_avg_1m: Some(0.56),
            backlog: Some(Backlog {
                outbox: Some(Depth {
                    waiting: 2,
                    oldest: Some("2026-08-20T09:00:00Z".into()),
                    given_up: 0,
                }),
                ..Backlog::default()
            }),
            backlog_delta: Some(BacklogDelta {
                outbox: Some(9),
                ..BacklogDelta::default()
            }),
            ..Homeostat::default()
        });
        let stats = RunStats::from(&outcome);
        // Nothing delivered mid-run, and recorded as such rather than unknown.
        assert_eq!(stats.delivered, Some(Vec::new()));
        let h = stats.homeostat.expect("recorded");
        assert_eq!(h.load_avg_1m, Some(0.56));
        assert_eq!(h.backlog_delta.unwrap().outbox, Some(9));

        // A run that did not ask for one records nothing rather than an empty
        // snapshot — absent and zero stay different all the way down.
        let unsampled = RunStats::from(&bare());
        assert_eq!(unsampled.homeostat, None);
    }
}

#[cfg(test)]
mod tests {
    /// A trigger's card shows the trigger's own answer: what is said in its
    /// session after its run ended — a resumed question, or the owner
    /// carrying on in the run's chat — is a later run's (review of #937).
    #[test]
    fn the_first_runs_answer_is_the_one_before_the_first_outcome() {
        use super::{Record, RunStats, Session};
        use crate::message::{Block, Message};
        let dir = std::env::temp_dir().join(format!("mecha-first-answer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let said = |t: &str| Record::Message(Message::assistant(vec![Block::text(t)]));
        let write = |name: &str, records: Vec<Record>| {
            let path = dir.join(name);
            let text: String = records
                .iter()
                .map(|r| serde_json::to_string(r).unwrap() + "\n")
                .collect();
            std::fs::write(&path, text).unwrap();
            path
        };
        let path = write(
            "later.jsonl",
            vec![
                Record::Message(Message::user("brief me")),
                said("a draft of the brief"),
                said("the brief"),
                said(""),
                Record::Outcome(RunStats::default()),
                Record::Message(Message::user("now something else")),
                said("an unrelated reply"),
                Record::Outcome(RunStats::default()),
            ],
        );
        assert_eq!(
            Session::first_run_answer(&path).unwrap().as_deref(),
            Some("the brief")
        );
        let path = write(
            "rewritten.jsonl",
            vec![
                said("before compaction"),
                Record::Rewrite {
                    messages: vec![Message::user("summary")],
                },
                Record::Outcome(RunStats::default()),
            ],
        );
        assert_eq!(
            Session::first_run_answer(&path).unwrap(),
            None,
            "a rewrite replaces what was seen"
        );
        let path = write("unfinished.jsonl", vec![said("half")]);
        assert_eq!(
            Session::first_run_answer(&path).unwrap(),
            None,
            "no run finished on file"
        );
    }

    #[test]
    fn content_readers_pass_over_test_and_stray_experiment_sessions() {
        let meta = |id: &str, kind: Option<SessionKind>| SessionMeta {
            id: id.into(),
            created_at: chrono::Utc::now(),
            provider: "local".into(),
            model: "m".into(),
            workspace: std::path::PathBuf::from("/w"),
            title: None,
            kind,
        };
        let listing = vec![
            (meta("web", Some(SessionKind::Web)), ()),
            (meta("legacy", None), ()),
            (meta("test", Some(SessionKind::Test)), ()),
            (meta("exp", Some(SessionKind::Experiment)), ()),
            (meta("driven", Some(SessionKind::Driven)), ()),
        ];
        let (admitted, skipped) = split_admitted(listing);
        let ids: Vec<_> = admitted.iter().map(|(m, _)| m.id.as_str()).collect();
        // Outside an experiment home (this test's), an experiment session is
        // contamination like a test one; an unmarked legacy session is work.
        // A driven session is never mined or distilled by default, in any
        // home: another agent was its principal (`DRIVER-DESIGN.md` D1).
        assert_eq!(ids, ["web", "legacy"]);
        assert_eq!(skipped, 3);
    }

    /// A rename is a record, and it has to survive the file it is written to.
    ///
    /// Two things this pins, both of which fail silently otherwise: that a
    /// `Title` record *serializes at all* (this enum is internally tagged, so
    /// a newtype variant wrapping a bare `String` fails at runtime, and the
    /// only symptom is a record that never lands); and that a reader applies
    /// the last one over the header while `peek_meta` keeps reporting the
    /// created title, which is where the `web: ` / `task: ` classification
    /// comes from.
    #[test]
    fn a_rename_survives_a_round_trip() {
        let dir = std::env::temp_dir().join(format!("mecha-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Session::create(
            &dir,
            SessionMeta {
                id: "20260901T000000-t".into(),
                created_at: chrono::Utc::now(),
                provider: "local".into(),
                model: "first".into(),
                workspace: std::path::PathBuf::from("/tmp"),
                title: Some("web: chat-8f3a".into()),
                kind: None,
            },
        )
        .unwrap();
        s.append_messages(&[crate::message::Message::user("go")])
            .unwrap();
        s.append(&Record::Title {
            title: "web: Ostrander nomination".into(),
        })
        .unwrap();
        s.append(&Record::Title {
            title: "web: Cape Town dates".into(),
        })
        .unwrap();

        let (meta, convo) = Session::load(&s.path).unwrap();
        assert_eq!(meta.title.as_deref(), Some("web: Cape Town dates"));
        assert_eq!(convo.messages.len(), 1, "a rename is not a message");
        assert_eq!(
            Session::peek_meta(&s.path).and_then(|m| m.title).as_deref(),
            Some("web: chat-8f3a"),
            "the header keeps the created title, so listing stays a one-line read"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D6 is enforced by the absence of a tool, and the absence is decided
    /// from the title's prefix — so a rename that changed the prefix would
    /// hand a resumed delegation back `kg_task_update`. Nothing writes such
    /// a rename today; the guard exists so that nothing can.
    #[test]
    fn a_rename_cannot_change_what_kind_of_session_this_is() {
        let dir = std::env::temp_dir().join(format!("mecha-kind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Session::create(
            &dir,
            SessionMeta {
                id: "20260902T000000-k".into(),
                created_at: chrono::Utc::now(),
                provider: "local".into(),
                model: "first".into(),
                workspace: std::path::PathBuf::from("/tmp"),
                title: Some("task: nominate someone for the Ostrander".into()),
                kind: None,
            },
        )
        .unwrap();
        s.append_messages(&[crate::message::Message::user("go")])
            .unwrap();
        // A rename that drops the kind: refused, and the session keeps the
        // name that decides its withholding.
        s.append(&Record::Title {
            title: "web: Ostrander nomination".into(),
        })
        .unwrap();
        let (meta, _) = Session::load(&s.path).unwrap();
        assert_eq!(
            meta.title.as_deref(),
            Some("task: nominate someone for the Ostrander"),
            "a rename must not be able to turn a delegation into a chat"
        );

        // A rename that keeps it: applied as normal.
        s.append(&Record::Title {
            title: "task: Ostrander nomination".into(),
        })
        .unwrap();
        let (meta, _) = Session::load(&s.path).unwrap();
        assert_eq!(meta.title.as_deref(), Some("task: Ostrander nomination"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One walk has to answer exactly what three walks answered, or the
    /// caller that swapped to it is reading a different transcript from the
    /// one everything else reads.
    #[test]
    fn one_pass_agrees_with_the_three_readers_it_replaces() {
        let dir = std::env::temp_dir().join(format!("mecha-onepass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Session::create(
            &dir,
            SessionMeta {
                id: "20260826T000000-x".into(),
                created_at: chrono::Utc::now(),
                provider: "local".into(),
                model: "first".into(),
                workspace: std::path::PathBuf::from("/tmp"),
                title: None,
                kind: None,
            },
        )
        .unwrap();
        s.append(&Record::Config(RunConfig {
            provider: "local".into(),
            model: "first".into(),
            ..Default::default()
        }))
        .unwrap();
        s.append_messages(&[crate::message::Message::user("go")])
            .unwrap();
        let row = |turns: u32, calls: u32| RunStats {
            turns,
            tool_calls: calls,
            usage_complete: true,
            stop_cause: Some(crate::agent::StopCause::Completed),
            ..RunStats::default()
        };
        s.append(&Record::Outcome(row(2, 3))).unwrap();
        s.append(&Record::Outcome(row(5, 7))).unwrap();

        let read = Session::read(&s.path).unwrap();
        let (meta, convo) = Session::load(&s.path).unwrap();
        assert_eq!(read.meta.id, meta.id);
        assert_eq!(read.convo.messages, convo.messages);
        assert_eq!(
            serde_json::to_string(&read.configs).unwrap(),
            serde_json::to_string(&Session::run_configs(&s.path).unwrap()).unwrap()
        );
        assert_eq!(
            serde_json::to_string(&read.episode).unwrap(),
            serde_json::to_string(&Session::episode_stats(&s.path).unwrap()).unwrap()
        );
        // And the fold is a fold, not the last row.
        let episode = read.episode.clone().unwrap();
        assert_eq!(episode.turns, 7);
        assert_eq!(episode.tool_calls, 10);

        let _ = std::fs::remove_dir_all(&dir);
    }
    use super::*;
    use crate::message::Block;

    fn tmpdir() -> crate::testdir::TestDir {
        crate::testdir::TestDir::new("session")
    }

    #[test]
    fn step_taint_requires_a_readable_transcript_and_merges_its_checkpoints() -> Result<()> {
        use StepTaint::*;
        let dir = tmpdir();
        let path = dir.join("lamps.jsonl");
        assert_eq!(StepTaint::of_session(&path), Unknown);
        let session = Session::create(&dir, meta_with_id("lamps"))?;
        assert_eq!(StepTaint::of_session(&path), Unknown);
        let clean = Record::Taint(Taint {
            private: true,
            untrusted: false,
        });
        session.append(&clean)?;
        assert_eq!(StepTaint::of_session(&path), Clean);
        session.append(&Record::Taint(Taint {
            private: false,
            untrusted: true,
        }))?;
        assert_eq!(StepTaint::of_session(&path), Outside);
        // A later clean checkpoint does not lower what the session read.
        session.append(&clean)?;
        assert_eq!(StepTaint::of_session(&path), Outside);
        // A run badge carries both axes across the whole conversation too.
        let turn = crate::conclusion::Turn::read(&path, None)?;
        assert_eq!(
            turn.taint,
            Some(Taint {
                private: true,
                untrusted: true
            })
        );
        assert_eq!(Session::last_outcome_and_taint(&path)?.1, turn.taint);
        std::fs::write(&path, format!("{}\n{{", serde_json::to_string(&clean)?))?;
        assert_eq!(StepTaint::of_session(&path), Unknown);
        // A record kind a newer build wrote is skipped; a taint record that
        // will not read, or a line with no kind, is not.
        let line = serde_json::to_string(&clean)?;
        std::fs::write(
            &path,
            format!("{line}\n{{\"record\":\"crate_count\",\"n\":3}}\n"),
        )?;
        assert_eq!(StepTaint::of_session(&path), Clean);
        std::fs::write(
            &path,
            format!("{line}\n{{\"record\":\"taint\",\"private\":3}}\n"),
        )?;
        assert_eq!(StepTaint::of_session(&path), Unknown);
        std::fs::write(&path, format!("{line}\n{{\"n\":3}}\n"))?;
        assert_eq!(StepTaint::of_session(&path), Unknown);
        Ok(())
    }

    #[test]
    fn step_taint_join_keeps_the_least_trusted_writer_in_either_order() {
        use StepTaint::*;
        for (a, b, expected) in [
            (Clean, Clean, Clean),
            (Clean, Unknown, Unknown),
            (Unknown, Unknown, Unknown),
            (Outside, Clean, Outside),
            (Outside, Unknown, Outside),
            (Outside, Outside, Outside),
        ] {
            assert_eq!(a.join(b), expected);
            assert_eq!(b.join(a), expected);
        }
    }

    fn meta_with_id(id: &str) -> SessionMeta {
        SessionMeta {
            id: id.to_string(),
            created_at: Utc::now(),
            provider: "scripted".into(),
            model: "test-model".into(),
            workspace: PathBuf::from("/tmp"),
            title: None,
            kind: None,
        }
    }

    #[test]
    fn a_spoken_direction_is_kept_on_file_and_changes_nothing_the_conversation_reads() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-directed")).unwrap();
        session
            .append_messages(&[
                Message::user("I finished the grant"),
                Message::assistant(vec![Block::text("Oh, you did it! Go rest.")]),
            ])
            .unwrap();
        let direction = crate::voice_direction::SpokenDirection {
            turn: "chatcmpl-1".into(),
            index: 1,
            sentence: "Go rest.".into(),
            direction: Some("soft and firm".into()),
            outcome: crate::voice_direction::Outcome::Ok,
            ..Default::default()
        };
        // Late, as they land live: after the reply, before the next turn.
        session
            .append(&Record::SpokenDirection(direction.clone()))
            .unwrap();
        session.append_messages(&[Message::user("thanks")]).unwrap();

        let (_, convo) = Session::load(&session.path).unwrap();
        assert_eq!(convo.messages.len(), 3, "a direction is not a message");
        assert_eq!(convo.messages[2].text(), "thanks");
        let raw = std::fs::read_to_string(&session.path).unwrap();
        let line = raw
            .lines()
            .find(|l| l.contains("\"record\":\"spoken_direction\""))
            .expect("the record is on file under its wire name");
        match serde_json::from_str::<Record>(line).unwrap() {
            Record::SpokenDirection(d) => assert_eq!(d, direction),
            other => panic!("read back as {other:?}"),
        }
        // And Listen's reader finds it, and only it — not a message that
        // merely quotes the wire name.
        session
            .append_messages(&[Message::user("what is a \"spoken_direction\"?")])
            .unwrap();
        assert_eq!(
            Session::spoken_directions(&session.path).unwrap(),
            vec![direction]
        );
    }

    #[test]
    fn concurrent_writers_never_merge_two_records_into_one_line() {
        let dir = tmpdir();
        let session = std::sync::Arc::new(
            Session::create(&dir, meta_with_id("20260101T000000-race")).unwrap(),
        );
        let writers: Vec<_> = (0..8)
            .map(|w| {
                let session = session.clone();
                std::thread::spawn(move || {
                    for i in 0..300 {
                        let text = format!("writer {w} record {i} {}", "x".repeat(200));
                        session
                            .append(&Record::Message(Message::user(text)))
                            .unwrap();
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let raw = std::fs::read_to_string(&session.path).unwrap();
        let mut records = 0;
        for line in raw.lines() {
            serde_json::from_str::<serde_json::Value>(line)
                .unwrap_or_else(|e| panic!("a merged or torn line ({e}): {:.120}", line));
            records += 1;
        }
        assert_eq!(
            records,
            1 + 8 * 300,
            "the header plus every record, one per line"
        );
    }

    #[test]
    fn a_transcript_round_trips_its_messages_and_its_taint() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-round")).unwrap();
        session
            .append_messages(&[
                Message::user("summarise this page"),
                Message::assistant(vec![Block::text("done")]),
            ])
            .unwrap();
        session
            .append(&Record::Taint(Taint {
                private: true,
                untrusted: true,
            }))
            .unwrap();

        let (meta, convo) = Session::load(&session.path).unwrap();

        assert_eq!(meta.model, "test-model");
        assert_eq!(convo.messages.len(), 2);
        assert_eq!(convo.messages[0].text(), "summarise this page");
        assert_eq!(convo.messages[1].text(), "done");
        // The whole point of recording it: provenance cannot be recovered by
        // re-reading the content, so a resumed conversation that had read a
        // hostile page must come back with the interlock still armed.
        assert!(convo.taint.trifecta_armed());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn historical_plan_examples_require_clean_evidence_and_matching_scope() {
        use crate::planning::{Feedback, StepFeedback, Verification};
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("goal-examples")).unwrap();
        let cfg = RunConfig {
            tools: vec!["todo".into()],
            rules_workspace: Some(PathBuf::from("/project")),
            rules_surface: Some(SessionKind::Task),
            ..Default::default()
        };
        session.append(&Record::Config(cfg)).unwrap();
        let mut message = Message::user("result");
        message.planning = Some(Feedback {
            steps: vec![StepFeedback {
                criterion: None,
                completion_batch: None,
                call_id: Some("c1".into()),
                step: "work".into(),
                goal: Some(crate::goal::GoalRef::Task("t1".into())),
                expected: Some("artifact exists".into()),
                expected_calls: Some(1),
                actual_calls: Some(1),
                verification: Verification::Passed,
                check_tampered: false,
            }],
            decisions: Vec::new(),
        });
        session.append_messages(&[message]).unwrap();
        let situation = crate::situation::Situation::of_run(
            &["todo".into()],
            Some(std::path::Path::new("/project")),
        )
        .on(Some(SessionKind::Task));
        assert!(
            crate::planning::examples(&dir, &situation)
                .unwrap()
                .is_empty(),
            "no taint coverage is unknown"
        );
        session
            .append(&Record::Taint(crate::agent::Taint::default()))
            .unwrap();
        assert_eq!(
            crate::planning::examples(&dir, &situation).unwrap().len(),
            1
        );
        let elsewhere = crate::situation::Situation::of_run(
            &["todo".into()],
            Some(std::path::Path::new("/other")),
        )
        .on(Some(SessionKind::Task));
        assert!(crate::planning::examples(&dir, &elsewhere)
            .unwrap()
            .is_empty());

        // The goal joins the example's scope like the other keys: a run
        // matched toward task t2 supplies examples only to a run toward t2,
        // while the run above, matched toward none, still supplies every run.
        let toward_t2 = Session::create(&dir, meta_with_id("goal-examples-t2")).unwrap();
        let t2 = || Some(crate::situation::GoalKey::Named("task:t2".parse().unwrap()));
        toward_t2
            .append(&Record::Config(RunConfig {
                tools: vec!["todo".into()],
                rules_workspace: Some(PathBuf::from("/project")),
                rules_surface: Some(SessionKind::Task),
                rules_goal: t2(),
                ..Default::default()
            }))
            .unwrap();
        let mut message = Message::user("result");
        message.planning = Some(Feedback {
            steps: vec![serde_json::from_value(serde_json::json!({
                "step": "draft", "goal": "task:t2", "verification": "passed"
            }))
            .unwrap()],
            decisions: Vec::new(),
        });
        toward_t2.append_messages(&[message]).unwrap();
        toward_t2
            .append(&Record::Taint(crate::agent::Taint::default()))
            .unwrap();
        let steps = |s: &crate::situation::Situation| {
            let mut v: Vec<String> = crate::planning::examples(&dir, s)
                .unwrap()
                .into_iter()
                .map(|e| e.step)
                .collect();
            v.sort();
            v
        };
        assert_eq!(steps(&situation), vec!["work"], "no goal presented");
        assert_eq!(
            steps(&situation.clone().toward(t2())),
            vec!["draft", "work"]
        );
        assert_eq!(
            steps(
                &situation
                    .clone()
                    .toward(Some(crate::situation::GoalKey::Named(
                        "task:t3".parse().unwrap()
                    )))
            ),
            vec!["work"]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn goal_confirmation_survives_rewrite_and_resume_and_unknown_clears_it() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("goal-resume")).unwrap();
        let mut convo = Conversation::user("original");
        convo.goal_anchor = Some(crate::goal::GoalRef::Task("confirmed".into()));
        session.record_run(&[], &convo).unwrap();
        let before = convo.messages.clone();
        convo.messages = vec![Message::user("compacted")];
        session.record_run(&before, &convo).unwrap();
        let (_, resumed) = Session::load(&session.path).unwrap();
        assert_eq!(resumed.goal_anchor, convo.goal_anchor);
        let unknown: Record =
            serde_json::from_str(r#"{"record":"goal_anchor","goal":"future:unread"}"#).unwrap();
        session.append(&unknown).unwrap();
        assert_eq!(Session::load(&session.path).unwrap().1.goal_anchor, None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A live grant survives a rewrite and a resume — a compaction
    /// summarises what was said, not what a person allowed — and a recorded
    /// grant that would no longer be admitted (its directory gone) is
    /// dropped on load rather than trusted.
    #[test]
    fn a_grant_survives_rewrite_and_resume_and_a_vanished_one_does_not() {
        use crate::grant::{Access, Grant, Source};
        let dir = tmpdir();
        let papers = dir.join("papers");
        let gone = dir.join("gone");
        std::fs::create_dir_all(&papers).unwrap();
        std::fs::create_dir_all(&gone).unwrap();
        let grant = |p: &std::path::Path, access| Grant {
            path: p.canonicalize().unwrap(),
            access,
            source: Source::Owner,
        };
        let session = Session::create(&dir, meta_with_id("grant-resume")).unwrap();
        let mut convo = Conversation::user("original");
        convo.grants = vec![grant(&papers, Access::Write), grant(&gone, Access::Read)];
        session.record_run(&[], &convo).unwrap();
        let before = convo.messages.clone();
        convo.messages = vec![Message::user("compacted")];
        session.record_run(&before, &convo).unwrap();
        std::fs::remove_dir_all(&gone).unwrap();

        let (_, resumed) = Session::load(&session.path).unwrap();
        assert_eq!(resumed.grants, vec![grant(&papers, Access::Write)]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Ending the grants is a fact the file keeps: grant, run, `/clear`, run,
    /// resume comes back with none. When records were unioned, an empty set
    /// had no wire form and the resume brought the grant back with nobody
    /// asked (review of #711).
    #[test]
    fn a_cleared_grant_stays_cleared_across_a_resume() {
        use crate::grant::{Access, Grant, Source};
        let dir = tmpdir();
        let papers = dir.join("papers");
        std::fs::create_dir_all(&papers).unwrap();
        let session = Session::create(&dir, meta_with_id("grant-clear")).unwrap();
        let mut convo = Conversation::user("open my papers");
        convo.grants = vec![Grant {
            path: papers.canonicalize().unwrap(),
            access: Access::Write,
            source: Source::Owner,
        }];
        session.record_run(&[], &convo).unwrap();
        assert_eq!(Session::load(&session.path).unwrap().1.grants.len(), 1);

        // What `/clear` leaves, and the run after it.
        let before = convo.messages.clone();
        let mut cleared = Conversation::user("something else");
        session.record_run(&before, &cleared).unwrap();
        assert!(Session::load(&session.path).unwrap().1.grants.is_empty());

        // And a later grant is the set again, not added to a stale one.
        cleared.grants = vec![Grant {
            path: dir.canonicalize().unwrap(),
            access: Access::Read,
            source: Source::Owner,
        }];
        let before = cleared.messages.clone();
        session.record_run(&before, &cleared).unwrap();
        assert_eq!(
            Session::load(&session.path).unwrap().1.grants,
            cleared.grants
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn record_run_appends_the_tail_when_the_run_only_appended() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-tail")).unwrap();
        let before = vec![Message::user("go")];
        session.append_messages(&before).unwrap();

        let mut after = Conversation::from(before.clone());
        after.push(Message::assistant(vec![Block::text("done")]));
        session.record_run(&before, &after).unwrap();

        let (_, convo) = Session::load(&session.path).unwrap();
        assert_eq!(convo.messages.len(), 2);
        assert_eq!(convo.messages[1].text(), "done");
        // And no rewrite record for the ordinary case: the file stays a plain
        // append log unless the run actually rewrote history.
        let text = std::fs::read_to_string(&session.path).unwrap();
        assert!(!text.contains("\"record\":\"rewrite\""), "{text}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn record_run_records_a_rewrite_when_compaction_touched_the_head() {
        // The regression this pins, from a 2026-08-07 benchmark transcript:
        // a compacted run recorded via the append-only slice kept the stale
        // head and skipped the rebuilt one, so the file held 8 assistant
        // turns of a 28-turn run, beginning mid-conversation, with no sign a
        // compaction had happened. Resuming that transcript resumes a
        // conversation the run never had.
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-rw")).unwrap();
        let before = vec![Message::user("go")];
        session.append_messages(&before).unwrap();

        // What compaction leaves behind: the head rewritten in place
        // (instruction plus summary), then the surviving tail.
        let mut head = before[0].clone();
        head.content
            .push(Block::text("[Earlier turns were compacted]"));
        let after = Conversation::from(vec![head, Message::assistant(vec![Block::text("done")])]);
        session.record_run(&before, &after).unwrap();

        let (_, convo) = Session::load(&session.path).unwrap();
        assert_eq!(convo.messages.len(), 2);
        assert!(
            convo.messages[0].text().contains("compacted"),
            "the rebuilt head must be what loads: {:?}",
            convo.messages[0].text()
        );
        assert_eq!(convo.messages[1].text(), "done");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The gap this closes: a run long enough to compact *itself* produced
    /// turns the file never saw — the front-end records at run end, and the
    /// rewrite record carries only what survived. With the pre-rewrite states
    /// walked first, the dropped turn is in the file (where `recall` searches
    /// the union) while `load` still returns only the final state.
    #[test]
    fn record_run_walks_the_states_a_mid_run_rewrite_replaced() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-midrun")).unwrap();
        let before = vec![Message::user("go")];
        session.append_messages(&before).unwrap();

        // The state the run reached before compaction: the opening message
        // plus a turn holding the detail the summary will drop.
        let mut reached = before.clone();
        reached.push(Message::assistant(vec![Block::text(
            "the magic number is 74656",
        )]));
        // What compaction left, then one more turn on top of it.
        let compacted = vec![
            Message::user("[summary: a number was computed]"),
            Message::assistant(vec![Block::text("done")]),
        ];
        let mut convo = Conversation::from(compacted);
        convo.rewritten = vec![reached];

        session.record_run(&before, &convo).unwrap();

        // Loading replays to the final state — the summary, not the head.
        let (_, loaded) = Session::load(&session.path).unwrap();
        assert_eq!(loaded.messages.len(), 2);
        assert!(loaded.messages[0].text().contains("summary"));

        // And the dropped detail is in the file all the same, which is what
        // recall's union over every recorded message reads back.
        let text = std::fs::read_to_string(&session.path).unwrap();
        assert!(
            text.contains("74656"),
            "the pre-rewrite turn never reached the file: {text}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_rewrite_drops_stale_taint_positions_instead_of_shadowing_later_ones() {
        // The record order the front-ends actually write, across two runs of
        // one chat session: run 1's messages and its clean checkpoint, then
        // run 2 compacts (a rewrite, shrinking the list) after reading a
        // hostile page, and checkpoints — `Rewrite` then `Taint`, with no
        // message record between. A stale checkpoint kept in any form sits
        // at-or-before the new length, and `covering` takes the *first*
        // checkpoint past an index, so keeping it hands every rewritten
        // message the older, clean taint — under-tainting, the one direction
        // the timeline must never be wrong in.
        let msg = || Message::user("m");
        let mut records: Vec<Record> = (0..10).map(|_| Record::Message(msg())).collect();
        records.push(Record::Taint(Taint {
            private: true,
            untrusted: false,
        }));
        records.push(Record::Rewrite {
            messages: vec![msg(), msg()],
        });
        records.push(Record::Taint(Taint {
            private: true,
            untrusted: true,
        }));

        let timeline = TaintTimeline::from_records(records);
        // Every position in the rewritten list is covered by the post-rewrite
        // checkpoint, which merged the dropped one's taint — over-taint,
        // never under.
        for index in 0..2 {
            let covering = timeline.covering(index).expect("a checkpoint covers it");
            assert!(
                covering.untrusted,
                "message {index} classified by a stale pre-rewrite checkpoint"
            );
            assert!(covering.private, "the dropped checkpoint's taint was lost");
        }
    }

    fn assert_goal_context_clear_taint_readers(before: Taint, after: Option<Taint>) {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-clear-taint")).unwrap();
        let mut records: Vec<Record> = (0..3)
            .map(|_| Record::Message(Message::user("Discarded conversation.")))
            .collect();
        records.push(Record::Taint(before));
        records.push(Record::GoalContextClear);
        let current = vec![
            Message::user("Inspect the new page."),
            Message::assistant(vec![Block::text("Synthetic page-derived reply.")]),
        ];
        records.extend(current.iter().cloned().map(Record::Message));
        if let Some(taint) = after {
            records.push(Record::Taint(taint));
            // Within the new conversation a later clean checkpoint still
            // cannot erase the untrusted provenance that already arrived.
            records.push(Record::Taint(Taint::default()));
        }
        for record in &records {
            session.append(record).unwrap();
        }
        let parsed = Session::read(&session.path).unwrap();
        let public = Session::taint_timeline(&session.path).unwrap();
        let direct = TaintTimeline::from_records(records);
        assert_eq!(parsed.convo.messages, current);
        assert_eq!(parsed.convo.taint, after.unwrap_or_default());
        for index in 0..=current.len() {
            let expected = if index < current.len() { after } else { None };
            assert_eq!(parsed.taint_timeline.covering(index), expected);
            assert_eq!(
                public.covering(index),
                expected,
                "public timeline diverged after clear at message {index}"
            );
            assert_eq!(
                direct.covering(index),
                expected,
                "record timeline diverged after clear at message {index}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn goal_context_clear_taint_does_not_let_an_old_clean_checkpoint_cover_new_untrusted_data() {
        assert_goal_context_clear_taint_readers(
            Taint {
                private: true,
                untrusted: false,
            },
            Some(Taint {
                private: false,
                untrusted: true,
            }),
        );
    }

    #[test]
    fn goal_context_clear_taint_torn_new_history_is_unknown() {
        assert_goal_context_clear_taint_readers(Taint::default(), None);
    }

    #[test]
    fn goal_context_clear_taint_discards_only_the_removed_conversations_taint() {
        assert_goal_context_clear_taint_readers(
            Taint {
                private: true,
                untrusted: true,
            },
            Some(Taint::default()),
        );
    }

    #[test]
    fn a_transcript_torn_after_a_rewrite_reports_unknown_not_clean() {
        // The process died between writing the rewrite and its taint
        // checkpoint. Nothing covers the rewritten messages, and `covering`
        // must say so — the learning classifier treats unknown as untrusted,
        // and a clean answer here would be the laundering path.
        let msg = || Message::user("m");
        let records = vec![
            Record::Message(msg()),
            Record::Taint(Taint {
                private: true,
                untrusted: true,
            }),
            Record::Rewrite {
                messages: vec![msg(), msg()],
            },
        ];
        let timeline = TaintTimeline::from_records(records);
        assert_eq!(timeline.covering(0), None);
        assert_eq!(timeline.covering(1), None);
    }

    #[test]
    fn taint_records_merge_so_a_later_clean_one_cannot_disarm_the_interlock() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-merge")).unwrap();

        // The order a real run writes them in: one leg arrives, then the other,
        // and the loop may checkpoint again with nothing new to say.
        session
            .append(&Record::Taint(Taint {
                untrusted: true,
                private: false,
            }))
            .unwrap();
        session
            .append(&Record::Taint(Taint {
                private: true,
                untrusted: false,
            }))
            .unwrap();
        session.append(&Record::Taint(Taint::default())).unwrap();

        let (_, convo) = Session::load(&session.path).unwrap();

        // Replacing rather than merging would leave this clean, and resuming
        // would hand the model the attacker's page with the guard switched off.
        assert!(convo.taint.private, "an earlier private leg was dropped");
        assert!(
            convo.taint.untrusted,
            "an earlier untrusted leg was dropped"
        );
        assert!(convo.taint.trifecta_armed());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_transcript_written_before_taint_was_recorded_loads_clean() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-old")).unwrap();
        session.append_messages(&[Message::user("hello")]).unwrap();

        let (_, convo) = Session::load(&session.path).unwrap();

        assert_eq!(convo.messages.len(), 1);
        assert!(!convo.taint.private);
        assert!(!convo.taint.untrusted);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_checkpoint_arms_the_axis_it_does_not_state() {
        use std::io::Write;
        let load = |line: &str| {
            let dir = tmpdir();
            let session = Session::create(&dir, meta_with_id("20261224T000000-half")).unwrap();
            session.append_messages(&[Message::user("lamps")]).unwrap();
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&session.path)
                .unwrap();
            writeln!(f, "{line}").unwrap();
            let (_, convo) = Session::load(&session.path).unwrap();
            let timeline = Session::taint_timeline(&session.path).unwrap();
            std::fs::remove_dir_all(&dir).ok();
            (convo.taint, timeline.covering(0))
        };
        let armed = Taint {
            private: true,
            untrusted: true,
        };
        // Half a checkpoint: the resume is armed, and so is what the
        // provenance gate reads for the message before it.
        let (resumed, covering) = load(r#"{"record":"taint","private":true}"#);
        assert_eq!(resumed, armed);
        assert_eq!(covering, Some(armed));
        assert_eq!(load(r#"{"record":"taint"}"#).0, armed);
        // What a writer stated in full is kept, clean included.
        let clean = load(r#"{"record":"taint","private":false,"untrusted":false}"#);
        assert_eq!(clean.0, Taint::default());
        assert_eq!(clean.1, Some(Taint::default()));
    }

    #[test]
    fn a_truncated_final_line_does_not_lose_the_rest_of_the_transcript() {
        use std::io::Write;
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-killed")).unwrap();
        session.append_messages(&[Message::user("first")]).unwrap();
        session
            .append(&Record::Taint(Taint {
                private: true,
                untrusted: false,
            }))
            .unwrap();

        // What a killed process leaves behind: a half-written final record.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&session.path)
            .unwrap();
        write!(file, "{{\"record\":\"message\",\"role\":\"assis").unwrap();
        drop(file);

        let (_, convo) = Session::load(&session.path).unwrap();

        assert_eq!(convo.messages.len(), 1);
        assert_eq!(convo.messages[0].text(), "first");
        assert!(
            convo.taint.private,
            "a torn last line lost the taint before it"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// `levers_off` is a wire format, and its degradation is the whole list.
    /// A lever this build does not know cannot be dropped from the set —
    /// dropped reads as *on* — so the record reads `None`, the same answer a
    /// transcript from before the field gives, and distinct from `Some([])`,
    /// which is a run that recorded every lever on.
    #[test]
    fn an_unknown_lever_reads_the_recorded_set_as_unknown_not_as_shorter() {
        use crate::harness::Lever;
        let known: RunConfig =
            serde_json::from_str(r#"{"levers_off":["compact_validate","mcp"]}"#).unwrap();
        assert_eq!(
            known.levers_off,
            Some(vec![Lever::CompactValidate, Lever::Mcp]),
            "read back in the order written — `of` is what sorts"
        );
        let all_on: RunConfig = serde_json::from_str(r#"{"levers_off":[]}"#).unwrap();
        assert_eq!(all_on.levers_off, Some(vec![]));
        let before: RunConfig = serde_json::from_str(r#"{"provider":"local"}"#).unwrap();
        assert_eq!(
            before.levers_off, None,
            "a transcript from before the field"
        );
        let newer: RunConfig =
            serde_json::from_str(r#"{"levers_off":["mcp","appraiser_pass"]}"#).unwrap();
        assert_eq!(
            newer.levers_off, None,
            "one unknown name makes the whole set unknown, never [mcp]"
        );
        // And the field is absent on the wire when unknown, so a record
        // written by this build never says `null` where an older reader
        // expects nothing.
        let wire = serde_json::to_string(&RunConfig::default()).unwrap();
        assert!(!wire.contains("levers_off"), "{wire}");
        let wire = serde_json::to_string(&RunConfig {
            levers_off: Some(vec![Lever::Boredom]),
            ..RunConfig::default()
        })
        .unwrap();
        assert!(wire.contains(r#""levers_off":["boredom"]"#), "{wire}");
    }

    /// The reasoning effort a run sent is on its record, and absent when
    /// unset, so a record from a provider without one is byte for byte what
    /// it was (review of #921).
    #[test]
    fn the_recorded_level_is_the_one_the_template_was_given() {
        use crate::config::ProviderConfig;
        let mut config = Config::default();
        config.providers.insert(
            "inkling".into(),
            ProviderConfig {
                kind: "local".into(),
                base_url: Some("http://127.0.0.1:8080".into()),
                model: Some("inkling-2-mini".into()),
                reasoning_effort: Some(" low ".into()),
                ..Default::default()
            },
        );
        config.providers.insert(
            "local".into(),
            ProviderConfig {
                kind: "local".into(),
                base_url: Some("http://127.0.0.1:8080".into()),
                model: Some("qwen3.6-35b-a3b".into()),
                ..Default::default()
            },
        );
        let presets = |b: &str, m: &str| {
            (b == "http://127.0.0.1:8080" && m == "inkling-2-mini").then(|| "medium".to_string())
        };
        let none = |_: &str, _: &str| None;
        // The entry's own model: its word was sent, trimmed.
        assert_eq!(
            recorded_level(&config, "inkling", "inkling-2-mini", none).as_deref(),
            Some("low")
        );
        // `--model` elsewhere: the word was not sent, so it is not recorded
        // (review of #941, where a probe then sent it to that model).
        assert_eq!(
            recorded_level(&config, "inkling", "qwen4-35b-a3b", none),
            None
        );
        // An entry with no word: the preset's level is what the template got.
        assert_eq!(
            recorded_level(&config, "local", "inkling-2-mini", presets).as_deref(),
            Some("medium")
        );
        assert_eq!(
            recorded_level(&config, "local", "qwen3.6-35b-a3b", presets),
            None
        );
        assert_eq!(
            recorded_level(&config, "nobody", "inkling-2-mini", presets),
            None
        );
        // A receipt keeps "names none" and "could not read" apart (review of
        // #941): read, no level is nothing; asked and unread, it is an
        // explicit unknown; never asked, there was no read to miss, so it is
        // what the session record says.
        let read = |_: &str| Some(true);
        let unread = |_: &str| Some(false);
        let never = |_: &str| None;
        assert_eq!(
            receipt_level(&config, "local", "qwen3.6-35b-a3b", presets, read),
            None
        );
        let unknown = receipt_level(&config, "local", "qwen3.6-35b-a3b", presets, unread);
        assert!(unknown.is_some_and(|u| u.starts_with("unknown")));
        assert_eq!(
            receipt_level(&config, "local", "qwen3.6-35b-a3b", presets, never),
            None
        );
        // Whatever the entry's kind: the record's rule reads any base's
        // presets, and the receipt's unknown follows the same base.
        let mut compatible = config.clone();
        compatible.providers.get_mut("local").unwrap().kind = "openai-compatible".into();
        assert!(
            receipt_level(&compatible, "local", "qwen3.6-35b-a3b", presets, unread)
                .is_some_and(|u| u.starts_with("unknown"))
        );
        // The entry's sent word needs no router read.
        assert_eq!(
            receipt_level(&config, "inkling", "inkling-2-mini", none, unread).as_deref(),
            Some("low")
        );
    }

    #[test]
    fn a_runs_reasoning_effort_is_recorded_only_when_sent() {
        let wire = serde_json::to_string(&RunConfig::default()).unwrap();
        assert!(!wire.contains("reasoning_effort"), "{wire}");
        let low = RunConfig {
            reasoning_effort: Some("low".into()),
            ..RunConfig::default()
        };
        let wire = serde_json::to_string(&low).unwrap();
        assert!(wire.contains(r#""reasoning_effort":"low""#), "{wire}");
        let back: RunConfig = serde_json::from_str(&wire).unwrap();
        assert_eq!(back.reasoning_effort.as_deref(), Some("low"));
        let before: RunConfig = serde_json::from_str(r#"{"provider":"local"}"#).unwrap();
        assert_eq!(
            before.reasoning_effort, None,
            "a record from before the field"
        );
    }

    /// `features_on` keeps `levers_off`'s wire rule: an unknown feature id
    /// makes the whole recorded set unknown, never shorter — dropped, it would
    /// read as *off*, and two arms differing in it as identical
    /// (FEATURES-DESIGN.md §5.1). A record from before the field reads `None`;
    /// `Some([])` is a run with every feature off.
    #[test]
    fn an_unknown_feature_reads_the_recorded_set_as_unknown_not_as_shorter() {
        use crate::feature::Feature;
        let known: RunConfig = serde_json::from_str(r#"{"features_on":["web","graph"]}"#).unwrap();
        assert_eq!(known.features_on, Some(vec![Feature::Web, Feature::Graph]));
        let light: RunConfig = serde_json::from_str(r#"{"features_on":[]}"#).unwrap();
        assert_eq!(light.features_on, Some(vec![]));
        let before: RunConfig = serde_json::from_str(r#"{"provider":"local"}"#).unwrap();
        assert_eq!(
            before.features_on, None,
            "a transcript from before the field"
        );
        let newer: RunConfig =
            serde_json::from_str(r#"{"features_on":["web","teleport"]}"#).unwrap();
        assert_eq!(newer.features_on, None, "never [web]");
        let wire = serde_json::to_string(&RunConfig::default()).unwrap();
        assert!(!wire.contains("features_on"), "{wire}");
        let wire = serde_json::to_string(&RunConfig {
            features_on: Some(vec![Feature::Frontdoor]),
            ..RunConfig::default()
        })
        .unwrap();
        assert!(wire.contains(r#""features_on":["frontdoor"]"#), "{wire}");
    }

    #[test]
    fn legacy_outcome_loads() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-legacy")).unwrap();
        let mut row = serde_json::to_value(Record::Outcome(RunStats {
            duration_secs: Some(1.5),
            ..Default::default()
        }))
        .unwrap();
        row["label"] = serde_json::json!("neutral");
        row["valence"] = serde_json::json!({"positive": 1.0});
        row["lessons"] = serde_json::json!(["retired"]);
        let mut text = std::fs::read_to_string(&session.path).unwrap();
        text.push_str(&row.to_string());
        std::fs::write(&session.path, text).unwrap();
        let t = Session::read(&session.path).unwrap();
        assert_eq!(t.outcomes.len(), 1);
        assert_eq!(t.outcomes[0].duration_secs, Some(1.5));
    }

    /// `Transcript::outcomes` / `outcome_positions`: every run's outcome, in
    /// order, each with the message count when it was written — the
    /// per-run placement the appraisal's stop reading needs, since the
    /// folded `episode` keeps only the *last* run's stop cause.
    #[test]
    fn read_keeps_every_outcome_with_its_position() {
        use crate::agent::StopCause;
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-stops")).unwrap();
        session
            .append_messages(&[Message::user("first"), Message::assistant(vec![])])
            .unwrap();
        let stopped = RunStats {
            stop_cause: Some(StopCause::Stopped),
            duration_secs: Some(1.5),
            ..Default::default()
        };
        session.append(&Record::Outcome(stopped)).unwrap();
        session
            .append_messages(&[Message::user("again"), Message::assistant(vec![])])
            .unwrap();
        let done = RunStats {
            stop_cause: Some(StopCause::Completed),
            duration_secs: Some(2.0),
            ..Default::default()
        };
        session.append(&Record::Outcome(done)).unwrap();

        let t = Session::read(&session.path).unwrap();
        assert_eq!(t.outcomes.len(), 2);
        assert_eq!(t.outcome_positions, vec![Some(2), Some(4)]);
        assert_eq!(t.outcomes[0].stop_cause, Some(StopCause::Stopped));
        let episode = t.episode.unwrap();
        assert_eq!(
            episode.stop_cause,
            Some(StopCause::Completed),
            "the fold keeps the last"
        );
        assert_eq!(episode.duration_secs, Some(3.5), "and sums the clock");

        // A summarising compaction replaces the head: the earlier outcomes'
        // places are gone and read `None`, never an index into a list they
        // were not recorded against (found on review). A later outcome is
        // placed in the new list.
        session
            .append(&Record::Rewrite {
                messages: vec![Message::user("summary of everything so far")],
            })
            .unwrap();
        session
            .append(&Record::Outcome(RunStats {
                stop_cause: Some(StopCause::Completed),
                ..Default::default()
            }))
            .unwrap();
        let t = Session::read(&session.path).unwrap();
        assert_eq!(t.outcome_positions, vec![None, None, Some(1)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A run from before the `GoalAnchor` record (an outcome with no
    /// anchor record since the previous one) is covered by none, not by
    /// the seed `run --resume --goal` writes *before* the next run, which
    /// would otherwise be the first record after its messages (review of
    /// #335). The resumed run's own messages take the seed.
    #[test]
    fn a_seed_on_resume_is_never_read_back_onto_runs_before_the_record() {
        use crate::goal::GoalRef;
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-seeded")).unwrap();
        // A run recorded before the anchor record existed.
        session
            .append_messages(&[Message::user("old"), Message::assistant(vec![])])
            .unwrap();
        session
            .append(&Record::Outcome(RunStats::default()))
            .unwrap();
        // A resume with a goal: the seed, then the run.
        let seeded: GoalRef = "task:t-sam".parse().unwrap();
        session
            .append(&Record::GoalAnchor {
                goal: Some(seeded.clone()),
            })
            .unwrap();
        session
            .append_messages(&[Message::user("resume"), Message::assistant(vec![])])
            .unwrap();
        session
            .append(&Record::GoalAnchor {
                goal: Some(seeded.clone()),
            })
            .unwrap();
        session
            .append(&Record::Outcome(RunStats::default()))
            .unwrap();
        let t = Session::read(&session.path).unwrap();
        assert_eq!(t.anchor_floor, 2);
        assert_eq!(
            t.anchor_covering(0),
            None,
            "the old run predates any record"
        );
        assert_eq!(t.anchor_covering(1), None);
        assert_eq!(t.anchor_covering(2), Some(&seeded), "the resumed run's own");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `GoalAnchor` records are placed among the messages and repaired by
    /// the outcomes' rule (row 2e-5a): clamped by a truncating rewrite, and
    /// placeless after a summarising one, so `anchor_covering` answers
    /// `None` for the rebuilt head rather than an anchor recorded against a
    /// list that no longer exists.
    #[test]
    fn anchor_positions_survive_a_rewrite_by_the_outcomes_rule() {
        use crate::goal::GoalRef;
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-anchors")).unwrap();
        let first: GoalRef = "task:t-northwind".parse().unwrap();
        let second: GoalRef = "trigger:lakeside".parse().unwrap();
        session
            .append_messages(&[Message::user("go"), Message::assistant(vec![])])
            .unwrap();
        session
            .append(&Record::GoalAnchor {
                goal: Some(first.clone()),
            })
            .unwrap();
        session
            .append_messages(&[Message::user("again"), Message::assistant(vec![])])
            .unwrap();
        session
            .append(&Record::GoalAnchor {
                goal: Some(second.clone()),
            })
            .unwrap();
        let t = Session::read(&session.path).unwrap();
        assert_eq!(
            t.anchors,
            vec![
                (Some(2), Some(first.clone())),
                (Some(4), Some(second.clone()))
            ]
        );
        assert_eq!(t.anchor_covering(1), Some(&first));
        assert_eq!(t.anchor_covering(2), Some(&second));
        assert_eq!(t.anchor_covering(4), None, "no record covers it yet");

        // A truncating rollback keeps the head: positions clamp.
        session
            .append(&Record::Rewrite {
                messages: vec![
                    Message::user("go"),
                    Message::assistant(vec![]),
                    Message::user("again"),
                ],
            })
            .unwrap();
        let t = Session::read(&session.path).unwrap();
        assert_eq!(t.anchors[1].0, Some(3));
        assert_eq!(t.anchor_covering(0), Some(&first));

        // A summarising compaction replaces the head: every place is gone.
        session
            .append(&Record::Rewrite {
                messages: vec![Message::user("summary of everything so far")],
            })
            .unwrap();
        let t = Session::read(&session.path).unwrap();
        assert_eq!(
            t.anchors,
            vec![(None, Some(first)), (None, Some(second.clone()))]
        );
        assert_eq!(t.anchor_covering(0), None);
        assert_eq!(
            t.convo.goal_anchor.as_ref(),
            Some(&second),
            "the conversation's is kept"
        );
        // …and stays placeless once a later run records its own: the
        // carried head never takes the next run's anchor, while that run's
        // own messages, appended after the compaction, do.
        let third: GoalRef = "request:r-dana".parse().unwrap();
        session
            .append_messages(&[Message::user("next"), Message::assistant(vec![])])
            .unwrap();
        session
            .append(&Record::GoalAnchor {
                goal: Some(third.clone()),
            })
            .unwrap();
        let t = Session::read(&session.path).unwrap();
        assert_eq!(t.anchor_floor, 1);
        assert_eq!(t.anchor_covering(0), None, "the rebuilt head stamps none");
        assert_eq!(t.anchor_covering(1), Some(&third));
        assert_eq!(t.convo.goal_anchor, Some(third), "the conversation's last");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fold missing one run's time is unknown, not shorter: `None`, never
    /// the partial sum — the opposite of the `or` the counters use, and on
    /// purpose. And an old row with no field reads `None`, not zero.
    #[test]
    fn a_duration_fold_missing_a_run_is_unknown_not_shorter() {
        let a = RunStats {
            duration_secs: Some(4.0),
            ..Default::default()
        };
        let b = RunStats::default();
        assert_eq!(RunStats::fold([a.clone(), b]).unwrap().duration_secs, None);
        let c = RunStats {
            duration_secs: Some(1.0),
            ..Default::default()
        };
        assert_eq!(RunStats::fold([a, c]).unwrap().duration_secs, Some(5.0));
        let old: RunStats = serde_json::from_str(r#"{"turns":3}"#).unwrap();
        assert_eq!(old.duration_secs, None);
        assert!(!serde_json::to_string(&old)
            .unwrap()
            .contains("duration_secs"));
    }

    #[test]
    fn run_configs_come_back_in_order_one_per_attach() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-cfg")).unwrap();

        // What a resume under different flags looks like on disk.
        let first = RunConfig {
            compact_at_tokens: None,
            ..RunConfig::default()
        };
        let second = RunConfig {
            compact_at_tokens: Some(1200),
            ..RunConfig::default()
        };
        session.append(&Record::Config(first)).unwrap();
        session
            .append_messages(&[Message::user("first run")])
            .unwrap();
        session.append(&Record::Config(second)).unwrap();

        let configs = Session::run_configs(&session.path).unwrap();

        assert_eq!(configs.len(), 2, "one record per attach, in order");
        assert_eq!(configs[0].compact_at_tokens, None);
        // The turns before and after are not comparable, and only a per-attach
        // record can say where the line is.
        assert_eq!(configs[1].compact_at_tokens, Some(1200));

        // And the messages still load, unbothered by the new record type.
        let (_, convo) = Session::load(&session.path).unwrap();
        assert_eq!(convo.messages.len(), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The replay driver's question, answered positionally: which config was
    /// in effect *at this message* — not `first()`, which replayed a resumed
    /// session's later attach under the first attach's system prompt and
    /// tool list, diverging for reasons that said nothing about the turn
    /// being probed.
    #[test]
    fn config_covering_names_the_attach_a_message_actually_ran_under() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-cover")).unwrap();
        let first = RunConfig::default();
        let second = RunConfig {
            compact_at_tokens: Some(1200),
            ..RunConfig::default()
        };
        session.append(&Record::Config(first)).unwrap();
        session
            .append_messages(&[
                Message::user("first attach"),
                Message::assistant(vec![Block::text("done")]),
            ])
            .unwrap();
        session.append(&Record::Config(second)).unwrap();
        session
            .append_messages(&[Message::user("second attach")])
            .unwrap();

        let t = Session::read(&session.path).unwrap();
        assert_eq!(
            t.config_covering(0).unwrap().compact_at_tokens,
            None,
            "message 0 ran under the first attach"
        );
        assert_eq!(
            t.config_covering(2).unwrap().compact_at_tokens,
            Some(1200),
            "message 2 ran under the second attach"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The failed-turn rollback writes a *truncating* rewrite — the new list
    /// is a strict prefix of the recorded one, nothing rewritten — and the
    /// review found the zero-clamp collapsing it anyway: one provider error
    /// in a resumed session made every head message report the newest
    /// attach's config, reintroducing the replay-under-the-wrong-config
    /// divergence the positional lookup exists to prevent. A truncation
    /// keeps its positions exact.
    #[test]
    fn a_truncating_rewrite_keeps_config_positions_exact() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-trunc")).unwrap();
        let a = RunConfig::default();
        let b = RunConfig {
            compact_at_tokens: Some(1200),
            ..RunConfig::default()
        };
        // Attach A: messages 0-1. Attach B: message 2, a user turn whose run
        // then fails.
        session.append(&Record::Config(a)).unwrap();
        session
            .append_messages(&[
                Message::user("first attach"),
                Message::assistant(vec![Block::text("done")]),
            ])
            .unwrap();
        session.append(&Record::Config(b)).unwrap();
        session
            .append_messages(&[Message::user("the turn that fails")])
            .unwrap();
        // The failed-turn rollback, exactly as every error arm now runs it:
        // restore-then-pop, then record the rolled-back state — a strict
        // prefix, which record_run expresses as a truncating Rewrite.
        let before = Session::load(&session.path).unwrap().1.messages;
        let mut convo = crate::agent::Conversation::from(before.clone());
        convo.roll_back_failed_turn(before.clone());
        session.record_run(&before, &convo).unwrap();

        let t = Session::read(&session.path).unwrap();
        assert_eq!(
            t.config_covering(0).unwrap().compact_at_tokens,
            None,
            "message 0 ran under attach A and must still say so after the rollback"
        );
        assert_eq!(
            t.config_covering(1).unwrap().compact_at_tokens,
            None,
            "message 1 likewise"
        );
        // A turn appended after the rollback runs under the attach still in
        // flight — B.
        assert_eq!(
            t.config_covering(2).unwrap().compact_at_tokens,
            Some(1200),
            "the next appended turn is attach B's"
        );

        // And a *fold* rewrite — same length, only the tail's content
        // extended, which is what a barge-in submit writes — preserves
        // positions the same way: message 0 still ran under attach A.
        let mut folded = Session::load(&session.path).unwrap().1.messages;
        let barged = Message::user("the turn that barged in");
        session.append(&Record::Message(barged.clone())).unwrap();
        folded.push(barged);
        crate::agent::append_user_text(&mut folded, "and another thing".into());
        session
            .append(&Record::Rewrite {
                messages: folded.clone(),
            })
            .unwrap();
        let t = Session::read(&session.path).unwrap();
        assert_eq!(
            t.config_covering(0).unwrap().compact_at_tokens,
            None,
            "a fold rewrite must not collapse the head onto the newest attach"
        );

        // An eviction-shaped rewrite — content changed *in place* (a
        // superseded result stubbed out), length at least the persisted
        // list's — preserves positions too: it changes what a message says,
        // never which message it is. Found on review: the head-equality
        // check wrongly failed this exact case, whose whole point is that
        // content differs.
        let mut evicted = folded.clone();
        evicted[1] = Message::assistant(vec![Block::text("[superseded]")]);
        session
            .append(&Record::Rewrite {
                messages: evicted.clone(),
            })
            .unwrap();
        let t = Session::read(&session.path).unwrap();
        assert_eq!(
            t.config_covering(0).unwrap().compact_at_tokens,
            None,
            "an in-place eviction must not collapse the head onto the newest attach"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A *summarising* rewrite replaces the list, so positions recorded
    /// against the old one are claims about a list that no longer exists —
    /// they clamp to zero, and the config in flight at the rewrite (the
    /// last of them) covers the rewritten head. This is the `fill(0)`
    /// branch's own coverage (found missing on review: the truncation test
    /// exercises only the in-place branch), so the fixture carries two
    /// configs and asserts the head resolves to the *newest*. A transcript
    /// with no configs at all answers `None`, never a default.
    #[test]
    fn config_covering_survives_a_rewrite_and_answers_none_without_configs() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-coverrw")).unwrap();
        let a = RunConfig::default();
        let b = RunConfig {
            compact_at_tokens: Some(1200),
            ..RunConfig::default()
        };
        session.append(&Record::Config(a)).unwrap();
        session
            .append_messages(&[
                Message::user("a long history"),
                Message::assistant(vec![Block::text("...")]),
            ])
            .unwrap();
        session.append(&Record::Config(b)).unwrap();
        session.append_messages(&[Message::user("more")]).unwrap();
        session
            .append(&Record::Rewrite {
                messages: vec![Message::user("[summary]")],
            })
            .unwrap();

        let t = Session::read(&session.path).unwrap();
        assert_eq!(
            t.config_covering(0).unwrap().compact_at_tokens,
            Some(1200),
            "a summarising rewrite's head resolves to the config in flight — \
             the newest of the clamped ones, not the first attach's"
        );

        let bare = Session::create(&dir, meta_with_id("20260101T000001-bare")).unwrap();
        bare.append_messages(&[Message::user("hello")]).unwrap();
        assert!(Session::read(&bare.path)
            .unwrap()
            .config_covering(0)
            .is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_transcript_recorded_before_this_existed_reports_no_configs() {
        // Not an error: it is the honest answer, and it is what tells a replay
        // driver the recording cannot be reproduced faithfully.
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-legacy")).unwrap();
        session.append_messages(&[Message::user("hello")]).unwrap();

        assert!(Session::run_configs(&session.path).unwrap().is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_taint_timeline_covers_each_message_with_its_runs_checkpoint() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-tl")).unwrap();

        // Run one: clean. Its checkpoint lands after its messages.
        session
            .append_messages(&[Message::user("list the files")])
            .unwrap();
        session
            .append_messages(&[Message::assistant(vec![Block::text("done")])])
            .unwrap();
        session.append(&Record::Taint(Taint::default())).unwrap();
        // Run two: a hostile page enters; the checkpoint records it.
        session
            .append_messages(&[Message::user("fetch that page")])
            .unwrap();
        session
            .append_messages(&[Message::assistant(vec![Block::text("fetched")])])
            .unwrap();
        session
            .append(&Record::Taint(Taint {
                untrusted: true,
                private: false,
            }))
            .unwrap();

        let tl = Session::taint_timeline(&session.path).unwrap();

        // Messages 0–1 are covered by the clean checkpoint...
        assert!(!tl.covering(0).unwrap().untrusted);
        assert!(!tl.covering(1).unwrap().untrusted);
        // ...2–3 by the armed one. Over-tainting within a run is the safe
        // direction: a fetch later in the same run counts against a message
        // before it, never the reverse.
        assert!(tl.covering(2).unwrap().untrusted);
        assert!(tl.covering(3).unwrap().untrusted);
        // Beyond the last checkpoint is unknown, and unknown is the caller's
        // cue to fail closed.
        assert_eq!(tl.covering(4).map(|t| t.untrusted), None);

        // `Session::read` builds the same timeline in its one pass — the
        // two must never disagree, or the single-read callers (`distill`,
        // the closure appraisal) classify provenance differently from the
        // dedicated reader.
        let carried = Session::read(&session.path).unwrap().taint_timeline;
        for i in 0..5 {
            assert_eq!(
                carried.covering(i).map(|t| t.untrusted),
                tl.covering(i).map(|t| t.untrusted),
                "read()'s carried timeline diverged from taint_timeline() at {i}"
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A transcript's lines, for a reader that takes the text.
    fn lines(records: &[Record]) -> String {
        records
            .iter()
            .map(|r| serde_json::to_string(r).unwrap() + "\n")
            .collect()
    }

    fn calling(id: &str) -> Record {
        Record::Message(Message::assistant(vec![Block::ToolUse {
            id: id.into(),
            name: "code".into(),
            input: serde_json::json!({"program": "print(1)"}),
        }]))
    }

    fn checkpoint(untrusted: bool) -> Record {
        Record::Taint(Taint {
            untrusted,
            private: false,
        })
    }

    /// The point of the reader: a call is answered by its own run's
    /// checkpoint. Outside content in a later run leaves an earlier call
    /// clean, where the session's last taint called both untrusted; outside
    /// content later in the same run counts against the call; and taint
    /// only grows, so a later run's clean record does not lighten it.
    #[test]
    fn a_call_is_covered_by_its_own_runs_checkpoint() {
        let text = lines(&[
            calling("before"),
            checkpoint(false),
            calling("same-run"),
            Record::Message(Message::user("the page said this")),
            checkpoint(true),
            calling("after"),
            checkpoint(false),
        ]);
        let covered = Session::taint_of_calls(&text);
        assert_eq!(covered["before"].map(|t| t.untrusted), Some(false));
        assert_eq!(covered["same-run"].map(|t| t.untrusted), Some(true));
        assert_eq!(covered["after"].map(|t| t.untrusted), Some(true));
        assert!(!covered.contains_key("never-written"));
    }

    /// Unknown is never clean: no checkpoint after the call, or a line that
    /// cannot be read before the checkpoint that would have covered it
    /// (it may have been the checkpoint that said otherwise). A call
    /// covered before the damage keeps its answer.
    #[test]
    fn a_call_with_no_readable_checkpoint_is_unknown() {
        let text = lines(&[calling("covered"), checkpoint(false), calling("torn")]);
        let covered = Session::taint_of_calls(&text);
        assert_eq!(covered["covered"].map(|t| t.untrusted), Some(false));
        assert_eq!(covered["torn"], None);

        let text = lines(&[calling("covered"), checkpoint(false), calling("damaged")])
            + "{\"record\":\"taint\",\"untrusted\":\n"
            + &lines(&[checkpoint(false), calling("later"), checkpoint(false)]);
        let covered = Session::taint_of_calls(&text);
        assert_eq!(covered["covered"].map(|t| t.untrusted), Some(false));
        assert_eq!(covered["damaged"], None);
        assert_eq!(covered["later"], None);
    }

    /// A rewrite that carries a call forward does not move it under a
    /// later checkpoint; a call a rewrite holds that no message did waits
    /// like any other; and an id two runs wrote under different taint
    /// names neither, so it is unknown.
    #[test]
    fn a_rewrite_keeps_a_calls_answer_and_a_reused_id_has_none() {
        let Record::Message(kept) = calling("early") else {
            unreachable!()
        };
        let Record::Message(new) = calling("only-in-rewrite") else {
            unreachable!()
        };
        let text = lines(&[
            calling("early"),
            calling("reused"),
            checkpoint(false),
            Record::Rewrite {
                messages: vec![kept, new],
            },
            calling("reused"),
            checkpoint(true),
        ]);
        let covered = Session::taint_of_calls(&text);
        assert_eq!(covered["early"].map(|t| t.untrusted), Some(false));
        assert_eq!(covered["only-in-rewrite"].map(|t| t.untrusted), Some(true));
        assert_eq!(covered["reused"], None);
    }

    /// An owner's clear starts the conversation again, as it does for the
    /// timeline: what was armed before it does not cover a call after it.
    #[test]
    fn a_clear_starts_the_merged_taint_again() {
        let text = lines(&[
            calling("armed"),
            checkpoint(true),
            Record::GoalContextClear,
            calling("fresh"),
            checkpoint(false),
        ]);
        let covered = Session::taint_of_calls(&text);
        assert_eq!(covered["armed"].map(|t| t.untrusted), Some(true));
        assert_eq!(covered["fresh"].map(|t| t.untrusted), Some(false));

        // A call whose run left no checkpoint before the clear is not
        // answered by the conversation that began after it.
        let text = lines(&[
            calling("uncovered"),
            Record::GoalContextClear,
            calling("fresh"),
            checkpoint(false),
        ]);
        let covered = Session::taint_of_calls(&text);
        assert_eq!(covered["uncovered"], None);
        assert_eq!(covered["fresh"].map(|t| t.untrusted), Some(false));
    }

    #[test]
    fn a_pre_taint_transcript_has_an_empty_timeline() {
        // Sessions recorded before taint existed can establish nothing, so
        // every position must come back None — which classification turns
        // into Untrusted, never Clean.
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-notl")).unwrap();
        session.append_messages(&[Message::user("hello")]).unwrap();

        let tl = Session::taint_timeline(&session.path).unwrap();
        assert!(tl.covering(0).is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn listing_reads_only_the_first_record_and_skips_files_without_a_header() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-peek")).unwrap();
        session.append_messages(&[Message::user("hello")]).unwrap();

        // A stray JSONL file whose first record is not a header is skipped —
        // the contract is now explicitly "the header is the first record",
        // which is where `create` writes it; buried headers no longer count,
        // and that is the price of listing without parsing every transcript.
        let stray = serde_json::to_string(&Record::Message(Message::user("orphan"))).unwrap();
        let meta = serde_json::to_string(&Record::Meta(meta_with_id("buried"))).unwrap();
        std::fs::write(dir.join("stray.jsonl"), format!("{stray}\n{meta}\n")).unwrap();

        let listed = Session::list(&dir).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].0.id, "20260101T000000-peek");

        // Skipped is not forgotten: the counting variant reports the same
        // sessions plus how many files it had to skip, so a reporting
        // caller can surface the rot the best-effort walk steps over.
        let (counted, unreadable) = Session::list_counting(&dir).unwrap();
        assert_eq!(counted.len(), 1);
        assert_eq!(unreadable, 1);

        // And the peek agrees with the full load about what the header says.
        let peeked = Session::peek_meta(&session.path).unwrap();
        let (loaded, _) = Session::load(&session.path).unwrap();
        assert_eq!(peeked.id, loaded.id);
        assert_eq!(peeked.model, loaded.model);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_run_error_is_recorded_as_a_closed_word_and_never_as_an_outcome() {
        use crate::provider::retry::ProviderError;

        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-errored")).unwrap();
        session.append_messages(&[Message::user("go")]).unwrap();

        // A host's context around the provider's error: the class is still
        // found, and the server's words are not kept.
        let error = anyhow::Error::new(ProviderError::Invalid("the quay ledger body".into()))
            .context("asking the model");
        let class = RunErrorClass::of(&error);
        assert_eq!(class, RunErrorClass::Invalid);
        session
            .record_run_error(class, FailedTurn::RolledBack)
            .unwrap();

        let text = std::fs::read_to_string(&session.path).unwrap();
        let line = text.lines().last().unwrap();
        assert!(!text.contains("quay ledger"), "{line}");
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(row["record"], "run_error");
        assert_eq!(row["class"], "invalid");
        assert_eq!(row["rolled_back"], true);
        assert!(row["ended_at"].is_string());

        // No reader takes it for a run that finished, and the conversation
        // a resume rebuilds is what it was.
        assert!(Session::outcomes(&session.path).unwrap().is_empty());
        let read = Session::read(&session.path).unwrap();
        assert_eq!(read.convo.messages.len(), 1);

        // The other classes. An overflow that arrived as bare text is still
        // an overflow, by the loop's own test.
        let of = |e: anyhow::Error| RunErrorClass::of(&e);
        assert_eq!(
            of(ProviderError::Transport.into()),
            RunErrorClass::Transport
        );
        assert_eq!(
            of(ProviderError::RateLimit { retry_after: None }.into()),
            RunErrorClass::RateLimit
        );
        assert_eq!(
            of(anyhow::anyhow!("exceed_context_size_error")),
            RunErrorClass::ContextOverflow
        );
        assert_eq!(
            of(anyhow::anyhow!("the stream closed")),
            RunErrorClass::Other
        );
        for class in [
            RunErrorClass::RateLimit,
            RunErrorClass::Overloaded,
            RunErrorClass::ServerError,
            RunErrorClass::Auth,
            RunErrorClass::Billing,
            RunErrorClass::ContextOverflow,
            RunErrorClass::Invalid,
            RunErrorClass::Transport,
            RunErrorClass::LocalOnly,
            RunErrorClass::Other,
        ] {
            assert_eq!(
                serde_json::to_value(class).unwrap(),
                class.as_str(),
                "the word a reader prints is the word on file"
            );
        }

        // A word from a later build, and a record with no class at all.
        for line in [
            r#"{"record":"run_error","class":"a_later_word","rolled_back":false}"#,
            r#"{"record":"run_error"}"#,
        ] {
            let Record::RunError {
                class, rolled_back, ..
            } = serde_json::from_str(line).unwrap()
            else {
                panic!("not a run error: {line}");
            };
            assert_eq!((class, rolled_back), (RunErrorClass::Other, false));
        }
    }

    #[test]
    fn an_outcome_record_survives_a_round_trip_and_does_not_disturb_the_transcript() {
        use crate::agent::{RunOutcome, StopCause, ToolCallTrace};
        use crate::message::StopReason;

        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-outcome")).unwrap();
        session
            .append_messages(&[Message::user("go"), Message::assistant(vec![])])
            .unwrap();

        let call = |is_error: bool, denied: bool, unknown: bool, staged: bool| ToolCallTrace {
            name: "fs_edit".into(),
            input: serde_json::json!({}),
            is_error,
            denied,
            blocked: false,
            unknown,
            staged,
            in_program: false,
            program: None,
        };
        let outcome = RunOutcome {
            duration_secs: None,
            homeostat: None,
            brief: None,
            resume_cache: None,
            context_overflows: 0,
            boredom_notices: 0,
            boredom_rungs: None,
            control: None,
            step_escalations_attempted: 0,
            step_escalations_revised: 0,
            step_nulls: 0,
            step_reopens: 0,
            step_completions: 0,
            step_measured: 0,
            goal_anchor: None,
            goal_plan_writes: 0,
            goal_drift_writes: 0,
            goal_unnamed_writes: 0,
            text: "done".into(),
            stop_reason: StopReason::EndTurn,
            usage: Usage {
                input_tokens: 10,
                output_tokens: 4,
                ..Usage::default()
            },
            turns: 3,
            refusal: None,
            exhausted: false,
            ended_on_failed_call: true,
            tool_calls: vec![
                call(true, false, false, false),
                call(false, false, true, false),
                call(false, true, false, false),
                call(false, false, false, true),
            ],
            malformed_tool_args: 1,
            blocked_sends: 2,
            taint: Taint {
                private: true,
                untrusted: false,
            },
            stop_cause: StopCause::Completed,
            compactions: 4,
            cost_usd: Some(0.5),
            usage_complete: true,
        };
        let before = Utc::now();
        session.record_outcome(&outcome).unwrap();

        let stats = Session::outcomes(&session.path).unwrap();
        assert_eq!(stats.len(), 1);
        let got = &stats[0];
        assert_eq!(got.turns, 3);
        assert_eq!(got.stop_cause, Some(StopCause::Completed));
        assert!(got.ended_on_failed_call);
        // The run's own clock, stamped as it is recorded and never by the
        // row's constructor, so a replay's fold invents none.
        let at = got.ended_at.expect("record_outcome stamps the time");
        assert!(at >= before && at <= Utc::now(), "{at}");
        assert_eq!(RunStats::from(&outcome).ended_at, None);
        let mut early = got.clone();
        early.ended_at = Some(before - chrono::Duration::hours(1));
        assert_eq!(
            RunStats::fold([early.clone(), got.clone()])
                .unwrap()
                .ended_at,
            Some(at)
        );
        assert_eq!(
            RunStats::fold([got.clone(), RunStats::default()])
                .unwrap()
                .ended_at,
            None,
            "a last run with no clock leaves the episode's end unknown"
        );
        assert_eq!(got.tool_calls, 4);
        // The environment refusing: the error and the unknown tool. A denial
        // is the harness working and must never be averaged in with failure.
        assert_eq!(got.tool_errors, 2);
        assert_eq!(got.tool_denied, 1);
        assert_eq!(got.tool_staged, 1);
        assert_eq!(got.malformed_tool_args, 1);
        assert_eq!(got.blocked_sends, 2);
        assert_eq!(got.compactions, 4);
        assert!(got.taint.private && !got.taint.untrusted);

        // And it is inert to every existing reader: the record is not a
        // message, so the conversation is unchanged, and `usage_totals`
        // counts `Summary` records only.
        let (_, convo) = Session::load(&session.path).unwrap();
        assert_eq!(convo.messages.len(), 2);
        assert_eq!(Session::usage_totals(&session.path).unwrap().1, 0);
    }

    #[test]
    fn an_episode_of_several_runs_sums_its_costs_and_takes_its_ending_from_the_last() {
        use crate::agent::{RunOutcome, StopCause, ToolCallTrace};
        use crate::message::StopReason;

        let outcome =
            |turns: u32, calls: usize, errored: bool, ended_failed: bool, cause| RunOutcome {
                duration_secs: None,
                homeostat: None,
                brief: None,
                resume_cache: None,
                context_overflows: 0,
                boredom_notices: 0,
                boredom_rungs: None,
                control: None,
                step_escalations_attempted: 0,
                step_escalations_revised: 0,
                step_nulls: 0,
                step_reopens: 0,
                step_completions: 0,
                step_measured: 0,
                goal_anchor: None,
                goal_plan_writes: 0,
                goal_drift_writes: 0,
                goal_unnamed_writes: 0,
                text: String::new(),
                stop_reason: StopReason::EndTurn,
                usage: Usage {
                    input_tokens: 10,
                    output_tokens: 1,
                    ..Usage::default()
                },
                turns,
                refusal: None,
                exhausted: false,
                ended_on_failed_call: ended_failed,
                tool_calls: (0..calls)
                    .map(|_| ToolCallTrace {
                        name: "fs_edit".into(),
                        input: serde_json::json!({}),
                        is_error: errored,
                        denied: false,
                        blocked: false,
                        unknown: false,
                        staged: false,
                        in_program: false,
                        program: None,
                    })
                    .collect(),
                malformed_tool_args: 1,
                blocked_sends: 0,
                taint: Taint {
                    private: true,
                    untrusted: false,
                },
                stop_cause: cause,
                compactions: 1,
                cost_usd: Some(0.25),
                usage_complete: true,
            };

        let mut stats = RunStats {
            usage_complete: true,
            ..RunStats::default()
        };
        // Turn one fails and ends over the failure; turn two recovers.
        stats.absorb(&outcome(2, 3, true, true, StopCause::MaxTurns));
        stats.absorb(&outcome(4, 5, false, false, StopCause::Completed));

        // Costs sum: the episode really did spend all of it.
        assert_eq!(stats.turns, 6);
        assert_eq!(stats.tool_calls, 8);
        assert_eq!(stats.tool_errors, 3);
        assert_eq!(stats.malformed_tool_args, 2);
        assert_eq!(stats.compactions, 2);
        assert_eq!(stats.cost_usd, Some(0.5));
        assert_eq!(stats.usage.input_tokens, 20);

        // The ending is the last run's. An episode whose first turn ended on
        // a failure and whose second recovered has not finished over one.
        assert_eq!(stats.stop_cause, Some(StopCause::Completed));
        assert!(!stats.ended_on_failed_call);

        // Taint merges and never resets: a later clean run does not un-read
        // what an earlier one read.
        assert!(stats.taint.private);
    }

    #[test]
    fn recorded_boredom_notice_is_still_harness_voice() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-boredom")).unwrap();
        // Built from the renderer kept for old transcripts, never written
        // out: the literal line is harness text that real chats contain.
        let notice = crate::boredom::Rung::Change
            .notice("build", &crate::boredom::Escapes { delegate: None });
        let notice = notice.as_str();
        let mut results = Message::user(notice);
        results.content.insert(
            0,
            Block::ToolResult {
                tool_use_id: "t1".into(),
                content: "ok".into(),
                is_error: false,
            },
        );
        session
            .append_messages(&[
                Message::user("go"),
                Message::assistant(vec![Block::ToolUse {
                    id: "t1".into(),
                    name: "build".into(),
                    input: serde_json::json!({}),
                }]),
                results,
            ])
            .unwrap();
        let messages = Session::read(&session.path).unwrap().convo.messages;
        assert!(crate::agent::is_harness_voice(&messages[2].text()));
        assert!(crate::learning::extract_interventions(&messages).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn boredom_rungs_are_unknown_on_old_records_and_fold_separately() {
        use crate::boredom::Rungs;
        let mut stats: RunStats = serde_json::from_str(r#"{"boredom_notices":2}"#).unwrap();
        assert_eq!(stats.boredom_rungs, None);
        for (count, highest) in [(2, 3), (1, 1)] {
            stats.merge(&RunStats {
                boredom_notices: Some(0),
                boredom_rungs: Some(Rungs {
                    count,
                    highest: Some(highest),
                }),
                ..Default::default()
            });
        }
        assert_eq!(stats.boredom_notices, Some(2));
        assert_eq!(
            stats.boredom_rungs,
            Some(Rungs {
                count: 3,
                highest: Some(3)
            })
        );
    }

    /// `merge` had no arm for this field at all, so `fold`'s first-row seed
    /// kept whatever the first run recorded and every later run's notices
    /// were silently dropped — diluting the exact rate the sensor exists to
    /// establish, in the direction `context_overflows`' own `Option` is
    /// there to prevent.
    #[test]
    fn boredom_notices_sum_across_an_episodes_runs_like_context_overflows() {
        let mut stats = RunStats {
            boredom_notices: Some(2),
            ..RunStats::default()
        };
        stats.merge(&RunStats {
            boredom_notices: Some(3),
            ..RunStats::default()
        });
        assert_eq!(stats.boredom_notices, Some(5));

        // `None` behaves like `context_overflows`: a live run always knows
        // its own count, so `None` only arises from a pre-sensor row, and
        // `or` keeps whichever side had a sensor rather than treating the
        // other's silence as zero.
        let mut unsampled = RunStats {
            boredom_notices: None,
            boredom_rungs: None,
            ..RunStats::default()
        };
        unsampled.merge(&RunStats {
            boredom_notices: Some(1),
            ..RunStats::default()
        });
        assert_eq!(unsampled.boredom_notices, Some(1));
    }

    #[test]
    fn one_lower_bound_turn_makes_the_whole_episode_a_lower_bound() {
        use crate::agent::{RunOutcome, StopCause};
        use crate::message::StopReason;

        let mut incomplete = RunOutcome {
            duration_secs: None,
            homeostat: None,
            brief: None,
            resume_cache: None,
            context_overflows: 0,
            boredom_notices: 0,
            boredom_rungs: None,
            control: None,
            step_escalations_attempted: 0,
            step_escalations_revised: 0,
            step_nulls: 0,
            step_reopens: 0,
            step_completions: 0,
            step_measured: 0,
            goal_anchor: None,
            goal_plan_writes: 0,
            goal_drift_writes: 0,
            goal_unnamed_writes: 0,
            text: String::new(),
            stop_reason: StopReason::Other,
            usage: Usage::default(),
            turns: 1,
            refusal: None,
            exhausted: true,
            ended_on_failed_call: false,
            tool_calls: Vec::new(),
            malformed_tool_args: 0,
            blocked_sends: 0,
            taint: Taint::default(),
            stop_cause: StopCause::Interrupted,
            compactions: 0,
            cost_usd: None,
            usage_complete: false,
        };

        let mut stats = RunStats {
            usage_complete: true,
            ..RunStats::default()
        };
        stats.absorb(&incomplete);
        assert!(!stats.usage_complete);

        // And it stays false: a later complete turn cannot repair a total
        // that already lost a measurement.
        incomplete.usage_complete = true;
        stats.absorb(&incomplete);
        assert!(!stats.usage_complete);
    }

    #[test]
    fn a_transcript_with_no_outcome_records_reads_as_empty_not_as_an_error() {
        // Sessions written before this record existed, and runs that died
        // before producing an outcome. Unknown is not zero-with-confidence,
        // but it must not be a failure either.
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-no-outcome")).unwrap();
        session.append_messages(&[Message::user("go")]).unwrap();
        assert!(Session::outcomes(&session.path).unwrap().is_empty());
    }

    /// The listing reader's taint is every checkpoint merged, and a
    /// transcript with none is `None` — unknown, never clean. A message whose
    /// text names the record tag is not a checkpoint.
    #[test]
    fn the_listing_reader_merges_every_taint_checkpoint_and_says_when_there_is_none() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-taint-list")).unwrap();
        session
            .append_messages(&[Message::user("say \"record\":\"taint\" twice")])
            .unwrap();
        let (outcome, taint) = Session::last_outcome_and_taint(&session.path).unwrap();
        assert!(outcome.is_none());
        assert_eq!(taint, None, "no checkpoint is unknown, not clean");

        session
            .append(&Record::Taint(Taint {
                private: false,
                untrusted: true,
            }))
            .unwrap();
        session
            .append(&Record::Taint(Taint {
                private: true,
                untrusted: false,
            }))
            .unwrap();
        session
            .append(&Record::Outcome(RunStats::default()))
            .unwrap();
        let (outcome, taint) = Session::last_outcome_and_taint(&session.path).unwrap();
        assert!(outcome.is_some());
        assert_eq!(
            taint,
            Some(Taint {
                private: true,
                untrusted: true
            }),
            "merged, so a later clean-looking checkpoint never clears an earlier leg"
        );
    }

    #[test]
    fn usage_totals_sum_every_run_and_report_zero_for_a_summaryless_file() {
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-usage")).unwrap();

        // No summary yet — a run that died mid-flight. Zero, not an error.
        assert_eq!(Session::usage_totals(&session.path).unwrap().1, 0);

        // Two runs on one session (chat, resume): the totals are the sum.
        session
            .append(&Record::Summary {
                usage: Usage {
                    input_tokens: 100,
                    output_tokens: 10,
                    ..Default::default()
                },
                turns: 2,
            })
            .unwrap();
        session
            .append(&Record::Summary {
                usage: Usage {
                    input_tokens: 50,
                    output_tokens: 5,
                    ..Default::default()
                },
                turns: 1,
            })
            .unwrap();

        let (usage, turns) = Session::usage_totals(&session.path).unwrap();
        assert_eq!(usage.input_tokens, 150);
        assert_eq!(usage.output_tokens, 15);
        assert_eq!(turns, 3);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn the_session_directory_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        // A fresh path, so `create` makes the directory itself.
        let root = tmpdir();
        let dir = root.join("sessions");
        Session::create(&dir, meta_with_id("20260101T000000-perms")).unwrap();

        // Transcripts hold whatever the tools returned — mail bodies
        // included — so the directory gets the token-file rule.
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The same leniency for a `rewrite` record, which carries a whole message
    /// list and is the record where dropping the line costs a compaction: the
    /// resumed conversation would be the pre-compaction one, oversized, with
    /// the summary gone.
    #[test]
    fn a_rewrite_from_a_newer_build_is_applied_minus_what_this_one_cannot_read() {
        use std::io::Write;
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-rewrite")).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&session.path)
            .unwrap();
        writeln!(
            file,
            r#"{{"record":"message","role":"user","content":[{{"type":"text","text":"before"}}]}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"record":"message","role":"assistant","content":[{{"type":"text","text":"long ago"}}]}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"record":"rewrite","messages":[{{"role":"user","content":[{{"type":"text","text":"compacted head"}},{{"type":"hologram","frames":2}}]}}]}}"#
        )
        .unwrap();
        drop(file);

        let t = Session::read(&session.path).unwrap();
        assert_eq!(
            t.convo.messages.len(),
            1,
            "the rewrite replaced the list: {:?}",
            t.convo.messages
        );
        assert!(t.convo.messages[0].text().contains("compacted head"));
        assert_eq!(
            t.convo.messages[0].content.len(),
            1,
            "the unknown block is dropped"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A closed enum in an append-only store is a wire format. A newer build
    /// writing a block kind or a stop cause this one does not know must cost
    /// the field, never the record: the message was dropped from the resumed
    /// conversation (orphaning any `tool_result` beside it) and the outcome
    /// vanished from the corpus.
    #[test]
    fn records_from_a_newer_build_degrade_to_what_this_one_can_read() {
        use std::io::Write;
        let dir = tmpdir();
        let session = Session::create(&dir, meta_with_id("20260101T000000-newer")).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&session.path)
            .unwrap();
        // An assistant turn carrying a block kind from the future beside one
        // we know, then the tool result that answers the known block.
        writeln!(
            file,
            r#"{{"record":"message","role":"assistant","content":[{{"type":"hologram","frames":3}},{{"type":"tool_use","id":"t1","name":"echo","input":{{}}}}]}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"record":"message","role":"user","content":[{{"type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false}}]}}"#
        )
        .unwrap();
        // An outcome whose stop cause this build has never heard of.
        writeln!(
            file,
            r#"{{"record":"outcome","turns":2,"stop_cause":"from_the_future","exhausted":false}}"#
        )
        .unwrap();
        // A message made only of unknown blocks has nothing to keep.
        writeln!(
            file,
            r#"{{"record":"message","role":"assistant","content":[{{"type":"hologram","frames":1}}]}}"#
        )
        .unwrap();
        drop(file);

        let t = Session::read(&session.path).unwrap();
        let messages = &t.convo.messages;
        assert_eq!(
            messages.len(),
            2,
            "the readable message and its result survive"
        );
        assert_eq!(
            messages[0].content.len(),
            1,
            "only the unknown block is dropped: {:?}",
            messages[0]
        );
        assert!(
            crate::compact::orphaned_tool_results(messages).is_empty(),
            "keeping the message is what keeps the pairing"
        );
        let episode = t.episode.expect("the outcome record survives");
        assert!(
            episode.stop_cause.is_none(),
            "an unknown cause is None, not a lost record"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_transcript_with_no_header_is_refused() {
        let dir = tmpdir();
        let path = dir.join("headerless.jsonl");
        let line = serde_json::to_string(&Record::Message(Message::user("orphan"))).unwrap();
        std::fs::write(&path, format!("{line}\n")).unwrap();

        let err = Session::load(&path).unwrap_err().to_string();
        assert!(err.contains("no session header"), "unexpected error: {err}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_ambiguous_id_prefix_is_an_error_rather_than_a_guess() {
        let dir = tmpdir();
        Session::create(&dir, meta_with_id("20260101T000000-aaaaaaaa")).unwrap();
        Session::create(&dir, meta_with_id("20260101T000000-bbbbbbbb")).unwrap();

        let err = Session::find(&dir, "20260101").unwrap_err().to_string();
        assert!(
            err.contains("matches 2 sessions"),
            "unexpected error: {err}"
        );

        // A full id still resolves, and resuming the wrong transcript is the
        // failure being guarded against.
        let path = Session::find(&dir, "20260101T000000-aaaaaaaa").unwrap();
        assert!(path.ends_with("20260101T000000-aaaaaaaa.jsonl"));

        assert!(Session::find(&dir, "nothing-like-this").is_err());

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- session kind -------------------------------------------------------

    fn kind_of(path: &Path) -> Option<SessionKind> {
        Session::read(path).unwrap().meta.kind
    }

    #[test]
    fn a_meta_row_from_before_kinds_existed_reads_as_unknown_not_any_surface() {
        let row = r#"{"id":"20260101T000000-old","created_at":"2026-01-01T00:00:00Z","provider":"local","model":"m","workspace":"/tmp"}"#;
        let meta: SessionMeta = serde_json::from_str(row).unwrap();
        assert_eq!(meta.kind, None);
    }

    #[test]
    fn a_kind_from_a_newer_build_degrades_to_unknown_rather_than_failing_the_record() {
        let row = r#"{"id":"20260101T000000-new","created_at":"2026-01-01T00:00:00Z","provider":"local","model":"m","workspace":"/tmp","kind":"hologram"}"#;
        let meta: SessionMeta = serde_json::from_str(row).unwrap();
        assert_eq!(meta.kind, None, "unknown, never an error");
        // And a kind of the wrong shape entirely — not merely an unknown
        // word — costs the field, never the record (found on review).
        for bad in ["7", r#"{"surface":"web"}"#, r#"["web"]"#, "true"] {
            let row = format!(
                r#"{{"id":"x","created_at":"2026-01-01T00:00:00Z","provider":"local","model":"m","workspace":"/tmp","kind":{bad}}}"#
            );
            let meta: SessionMeta =
                serde_json::from_str(&row).unwrap_or_else(|e| panic!("{bad}: {e}"));
            assert_eq!(meta.kind, None);
        }
    }

    /// §17.7 item 4's fields on the record: the anchor is lenient on read
    /// like every goal reference, the counts are unknown before the sensor,
    /// and a fold keeps the later run's anchor while summing the counts.
    #[test]
    fn the_goal_anchor_and_drift_counts_round_trip_fold_and_degrade_leniently() {
        use crate::goal::GoalRef;
        let a = RunStats {
            goal_anchor: Some(GoalRef::Task("t1".into())),
            goal_plan_writes: Some(2),
            goal_drift_writes: Some(1),
            ..Default::default()
        };
        let json = serde_json::to_string(&a).unwrap();
        assert!(json.contains("\"goal_anchor\":\"task:t1\""), "{json}");
        let back: RunStats = serde_json::from_str(&json).unwrap();
        assert_eq!(back.goal_anchor, a.goal_anchor);
        assert_eq!(back.goal_plan_writes, Some(2));

        // Before the sensor: absent on the wire, unknown on read.
        let old: RunStats = serde_json::from_str("{}").unwrap();
        assert_eq!(old.goal_anchor, None);
        assert_eq!(old.goal_plan_writes, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("goal_"));

        // A newer kind costs the anchor, not the row.
        let newer: RunStats =
            serde_json::from_str(r#"{"goal_anchor":"epic:7","goal_plan_writes":1}"#).unwrap();
        assert_eq!(newer.goal_anchor, None);
        assert_eq!(newer.goal_plan_writes, Some(1));

        // The fold: the later anchor stands, counts sum, unknown stays out.
        let b = RunStats {
            goal_anchor: Some(GoalRef::Charter("do-no-harm".into())),
            goal_plan_writes: Some(3),
            goal_drift_writes: Some(0),
            ..Default::default()
        };
        let mut folded = a.clone();
        folded.merge(&b);
        assert_eq!(folded.goal_anchor, b.goal_anchor);
        assert_eq!(folded.goal_plan_writes, Some(5));
        assert_eq!(folded.goal_drift_writes, Some(1));
        let mut kept = a.clone();
        kept.merge(&RunStats::default());
        assert_eq!(
            kept.goal_anchor, a.goal_anchor,
            "an anchorless later run keeps it"
        );
        assert_eq!(kept.goal_plan_writes, Some(2));
    }

    #[test]
    fn a_kind_round_trips_on_the_wire_in_snake_case() {
        for kind in SessionKind::ALL {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
            assert_eq!(serde_json::from_str::<SessionKind>(&json).unwrap(), kind);
            assert_eq!(SessionKind::parse_lenient(kind.as_str()), Some(kind));
        }
        // Compiler-forced, not a length literal: `ALL` is `[SessionKind; 12]`,
        // so a length assert is a tautology about its own type and a
        // twelfth variant with an updated `as_str` and a forgotten `ALL`
        // entry would leave every test green while the binary read its own
        // rows back as unknown (found on review). A new variant fails this
        // match, and the arm the author then writes forces the `ALL` entry.
        fn position(k: SessionKind) -> usize {
            match k {
                SessionKind::Run => 0,
                SessionKind::Chat => 1,
                SessionKind::Tui => 2,
                SessionKind::Web => 3,
                SessionKind::Voice => 4,
                SessionKind::Task => 5,
                SessionKind::Trigger => 6,
                SessionKind::Frontdoor => 7,
                SessionKind::Mail => 8,
                SessionKind::Slack => 9,
                SessionKind::Test => 10,
                SessionKind::Experiment => 11,
                SessionKind::Driven => 12,
            }
        }
        assert!(
            SessionKind::ALL
                .iter()
                .enumerate()
                .all(|(i, k)| position(*k) == i),
            "every variant, in `ALL`, once, in order"
        );
    }

    #[test]
    fn the_front_ends_kind_is_written_and_read_back() {
        let dir = tmpdir();
        let mut meta = meta_with_id("20260101T000000-web");
        meta.kind = Some(SessionKind::Web);
        let s = Session::create(&dir, meta).unwrap();
        assert_eq!(kind_of(&s.path), Some(SessionKind::Web));
        let none = Session::create(&dir, meta_with_id("20260101T000001-none")).unwrap();
        assert_eq!(
            kind_of(&none.path),
            None,
            "no front-end kind and no override: unknown"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `Session::create` reads the process environment, and every test in
    /// this binary shares one — a `set_var` here made `runlog`'s scans see
    /// `Test` sessions and drop them, in a different module, on the first
    /// run. So the override is exercised in a child process: this test runs
    /// the (ignored) probe below through the test binary itself with the
    /// variable set, and grades the exit status.
    #[test]
    fn the_env_override_narrows_to_a_corpus_mark_and_never_widens_to_anything_else() {
        let exe = std::env::current_exe().unwrap();
        for (value, expect) in [
            ("test", "test"),
            // What `mecha exp` marks its child runs with (D13).
            ("experiment", "experiment"),
            // The third and last: a driver's runs on real work
            // (`DRIVER-DESIGN.md` D1).
            ("driven", "driven"),
            // A near miss is a surface claimed, not a mark: ignored.
            ("drive", "run"),
            ("web", "run"),
            ("", "run"),
        ] {
            let out = std::process::Command::new(&exe)
                .args([
                    // The full path: `--exact` matches it, and a bare name
                    // matched nothing, so the child ran zero tests and
                    // passed — this probe was vacuous until 2026-09-24.
                    "session::tests::kind_override_probe",
                    "--exact",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(SESSION_KIND_ENV, value)
                .env("MECHA_KIND_PROBE_EXPECT", expect)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{SESSION_KIND_ENV}={value:?} expecting {expect}:\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                String::from_utf8_lossy(&out.stdout).contains("1 passed"),
                "the probe must actually run:\n{}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
    }

    /// A unit test process ignores a smoke-test mark exported in its shell:
    /// a child run with `MECHA_SESSION_KIND=test` and *no* probe opt-in
    /// writes a `run` session as `run`. CI never exports the variable, so
    /// without this the hermeticity could go away with every test green.
    #[test]
    fn a_unit_test_ignores_the_shells_smoke_test_mark() {
        let exe = std::env::current_exe().unwrap();
        let out = std::process::Command::new(&exe)
            .args([
                "session::tests::hermetic_kind_probe",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(SESSION_KIND_ENV, "test")
            .env_remove("MECHA_KIND_PROBE_EXPECT")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "the probe must actually run:\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    /// The child half of `a_unit_test_ignores_the_shells_smoke_test_mark`.
    #[test]
    #[ignore]
    fn hermetic_kind_probe() {
        assert_eq!(std::env::var(SESSION_KIND_ENV).as_deref(), Ok("test"));
        let dir = tmpdir();
        let mut meta = meta_with_id("20260101T000000-run");
        meta.kind = Some(SessionKind::Run);
        let s = Session::create(&dir, meta).unwrap();
        assert_eq!(kind_of(&s.path), Some(SessionKind::Run));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The child half of
    /// `the_env_override_narrows_to_test_or_experiment_and_never_widens_to_anything_else`.
    /// Ignored so it never runs in the
    /// ordinary sweep, where it would read whatever the environment
    /// happened to hold.
    #[test]
    #[ignore]
    fn kind_override_probe() {
        let expect =
            SessionKind::parse_lenient(&std::env::var("MECHA_KIND_PROBE_EXPECT").unwrap()).unwrap();
        let dir = tmpdir();
        let mut meta = meta_with_id("20260101T000000-run");
        meta.kind = Some(SessionKind::Run);
        let s = Session::create(&dir, meta).unwrap();
        assert_eq!(
            kind_of(&s.path),
            Some(expect),
            "the override narrows and never widens"
        );
        let none = Session::create(&dir, meta_with_id("20260101T000001-none")).unwrap();
        // Under either override a session with no surface of its own takes
        // the override's kind. `experiment` was added to the override (D13)
        // while this probe matched nothing, so its expectation still said
        // only `test` did — found when the probe first actually ran.
        let expect_none = matches!(
            expect,
            SessionKind::Test | SessionKind::Experiment | SessionKind::Driven
        )
        .then_some(expect);
        assert_eq!(
            kind_of(&none.path),
            expect_none,
            "an unknown surface under the override takes its kind; without it, unknown"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- declared checks -----------------------------------------------------

    #[test]
    fn checks_are_counted_off_the_trace_by_name_and_fold_like_boredom_notices() {
        let trace = |name: &str, is_error: bool, denied: bool| crate::agent::ToolCallTrace {
            name: name.into(),
            input: serde_json::json!({}),
            is_error,
            denied,
            blocked: false,
            unknown: false,
            staged: false,
            in_program: false,
            program: None,
        };
        let o = crate::agent::RunOutcome {
            duration_secs: None,
            context_overflows: 0,
            boredom_notices: 0,
            boredom_rungs: None,
            control: None,
            step_escalations_attempted: 0,
            step_escalations_revised: 0,
            step_nulls: 0,
            step_reopens: 0,
            step_completions: 0,
            step_measured: 0,
            goal_anchor: None,
            goal_plan_writes: 0,
            goal_drift_writes: 0,
            goal_unnamed_writes: 0,
            text: String::new(),
            stop_reason: crate::message::StopReason::EndTurn,
            usage: crate::message::Usage::default(),
            turns: 1,
            refusal: None,
            exhausted: false,
            ended_on_failed_call: false,
            tool_calls: vec![
                trace("shell", false, false),
                trace(crate::step::CHECK_TRACE, false, false),
                trace(crate::step::CHECK_TRACE, true, false),
                trace(crate::step::CHECK_TRACE, true, true),
            ],
            malformed_tool_args: 0,
            blocked_sends: 0,
            taint: crate::agent::Taint::default(),
            homeostat: None,
            brief: None,
            resume_cache: None,
            stop_cause: crate::agent::StopCause::Completed,
            compactions: 0,
            usage_complete: true,
            cost_usd: None,
        };
        let stats = RunStats::from(&o);
        assert_eq!(
            (stats.checks_declared, stats.checks_passed),
            (Some(2), Some(1))
        );
        assert_eq!(
            stats.tool_calls, 1,
            "harness checks have their own counters, separate from model work"
        );

        let mut folded = stats.clone();
        folded.merge(&stats);
        assert_eq!(
            (folded.checks_declared, folded.checks_passed),
            (Some(4), Some(2))
        );
        let old = RunStats::default();
        assert_eq!(
            old.checks_declared, None,
            "a row from before the record is unknown"
        );
        let mut mixed = old.clone();
        mixed.merge(&stats);
        assert_eq!(mixed.checks_declared, Some(2));
        let row: RunStats = serde_json::from_str(r#"{"turns":1,"usage":{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}"#).unwrap();
        assert_eq!(row.checks_passed, None);
    }

    #[test]
    fn backlog_delta_sums_across_an_episodes_runs_while_the_conditions_stay_the_first_runs() {
        use crate::backlog::BacklogDelta;
        use crate::homeostat::Homeostat;
        let run = |load: f32, delta: Option<BacklogDelta>| RunStats {
            homeostat: Some(Homeostat {
                load_avg_1m: Some(load),
                backlog_delta: delta,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut folded = run(
            1.0,
            Some(BacklogDelta {
                questions: Some(1),
                ..Default::default()
            }),
        );
        folded.merge(&run(
            9.0,
            Some(BacklogDelta {
                questions: Some(-2),
                outbox: Some(-1),
                ..Default::default()
            }),
        ));
        let h = folded.homeostat.unwrap();
        assert_eq!(h.load_avg_1m, Some(1.0), "a condition: the first run's");
        assert_eq!(h.backlog_delta.unwrap().net(), Some(-2), "an act: summed");
        // A first run without the sensor takes the later run's delta rather
        // than pinning the field to absent forever.
        let mut none_first = run(1.0, None);
        none_first.merge(&run(
            2.0,
            Some(BacklogDelta {
                outbox: Some(-1),
                ..Default::default()
            }),
        ));
        assert_eq!(
            none_first.homeostat.unwrap().backlog_delta.unwrap().net(),
            Some(-1)
        );
    }

    /// S5's per-item delta folds like the net one: the flows and each
    /// charter line's delta are acts, summed across an episode's runs,
    /// while the reading beside them stays the first run's condition.
    #[test]
    fn per_item_flows_and_line_deltas_sum_across_an_episodes_runs() {
        use crate::backlog::{BacklogDelta, Flow, Flows};
        use crate::homeostat::Homeostat;
        use crate::reading::{LineReading, Reading};
        let run = |added: u64, cleared: u64, reading: Reading| RunStats {
            homeostat: Some(Homeostat {
                backlog_delta: Some(BacklogDelta {
                    outbox: Some(added as i64 - cleared as i64),
                    flow: Some(Flows {
                        outbox: Some(Flow { added, cleared }),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                charter: Some(vec![LineReading {
                    line: "replies".into(),
                    kind: crate::charter::SensorKind::OutboxAge,
                    setpoint: "24h".into(),
                    reading,
                    items: None,
                    delta: Some(Flow { added, cleared }),
                    withdrawn: false,
                }]),
                ..Default::default()
            }),
            ..Default::default()
        };
        // Added one and sent one: the net reads zero, the flow does not.
        let mut folded = run(1, 1, Reading::Nothing);
        folded.merge(&run(2, 0, Reading::Unread));
        let h = folded.homeostat.unwrap();
        let d = h.backlog_delta.unwrap();
        assert_eq!(d.outbox, Some(2));
        assert_eq!(
            d.flow.unwrap().outbox,
            Some(Flow {
                added: 3,
                cleared: 1
            })
        );
        let line = &h.charter.unwrap()[0];
        assert_eq!(
            line.delta,
            Some(Flow {
                added: 3,
                cleared: 1
            })
        );
        assert_eq!(
            line.reading,
            Reading::Nothing,
            "a condition: the first run's"
        );
    }
}

#[cfg(test)]
mod rules_arm_tests {
    use super::*;

    /// §17.7 item 1: a record from before the fields reads as *unknown*,
    /// never as "no rules" — and a record that carried nothing says so.
    #[test]
    fn a_config_from_before_rules_hash_reads_unknown_and_never_empty() {
        let old: RunConfig = serde_json::from_str(r#"{"mecha_version":"0"}"#).unwrap();
        assert_eq!(old.rules_hash, None);
        assert!(old.rule_ids.is_empty());
        assert_eq!(old.rules_workspace, None, "before the field: no key");
        assert_eq!(old.rules_surface, None);
        assert!(!serde_json::to_string(&old)
            .unwrap()
            .contains("rules_workspace"));
        assert!(!serde_json::to_string(&old)
            .unwrap()
            .contains("rules_surface"));
        let odd: RunConfig =
            serde_json::from_str(r#"{"mecha_version":"0","rules_surface":"hologram"}"#).unwrap();
        assert_eq!(
            odd.rules_surface, None,
            "a surface this build cannot name costs the field"
        );
        let on_web = RunConfig {
            rules_surface: Some(SessionKind::Web),
            ..Default::default()
        };
        let back: RunConfig =
            serde_json::from_str(&serde_json::to_string(&on_web).unwrap()).unwrap();
        assert_eq!(back.rules_surface, Some(SessionKind::Web));
        let jailed = RunConfig {
            rules_workspace: Some(PathBuf::from("/w")),
            ..Default::default()
        };
        let back: RunConfig =
            serde_json::from_str(&serde_json::to_string(&jailed).unwrap()).unwrap();
        assert_eq!(back.rules_workspace.as_deref(), Some(Path::new("/w")));
        // The goal: absent before the field, round-trips when named, and a
        // kind this build cannot name is kept — never read as no goal, which
        // the miner would stamp as a key that matches every goal.
        use crate::situation::GoalKey;
        assert_eq!(old.rules_goal, None, "before the field: no key");
        assert!(!serde_json::to_string(&old).unwrap().contains("rules_goal"));
        let toward = RunConfig {
            rules_goal: Some(GoalKey::Named("trigger:morning".parse().unwrap())),
            ..Default::default()
        };
        let raw = serde_json::to_string(&toward).unwrap();
        assert!(raw.contains(r#""rules_goal":"trigger:morning""#), "{raw}");
        let back: RunConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(back.rules_goal, toward.rules_goal);
        let newer: RunConfig =
            serde_json::from_str(r#"{"mecha_version":"0","rules_goal":"dream:x"}"#).unwrap();
        assert_eq!(newer.rules_goal, Some(GoalKey::Unread("dream:x".into())));
        assert!(serde_json::to_string(&newer)
            .unwrap()
            .contains(r#""rules_goal":"dream:x""#));
        assert!(old.rules_arm_note(None).contains("unknown"));
        assert!(!serde_json::to_string(&old).unwrap().contains("rules_hash"));

        let none = crate::learning::RulesCarried::none();
        let recorded = RunConfig {
            rules_hash: Some(none.hash.clone()),
            ..Default::default()
        };
        let note = recorded.rules_arm_note(Some(&[]));
        assert!(note.contains(&none.hash));
        assert!(note.contains("0 delivered"));
        assert!(!note.contains("unknown"));
        assert!(recorded.rules_arm_note(None).contains("unknown"));

        let back: RunConfig =
            serde_json::from_str(&serde_json::to_string(&recorded).unwrap()).unwrap();
        assert_eq!(back.rules_hash, recorded.rules_hash);
    }

    /// A run from this build records `Some(empty)` for what it delivered
    /// mid-run — nothing, and said — while an older outcome loads `None`.
    /// Folding keeps the distinction: known + known concatenates, unknown
    /// defers to known.
    #[test]
    fn delivered_is_recorded_empty_by_this_build_and_unknown_from_before() {
        let old: RunStats = serde_json::from_str(r#"{"turns":1}"#).unwrap();
        assert_eq!(old.delivered, None);
        let d = |id: &str, turn: u32| Delivery {
            rule_id: id.into(),
            turn,
        };
        let mut a = RunStats {
            delivered: Some(vec![d("r-1", 2)]),
            ..Default::default()
        };
        a.merge(&RunStats {
            delivered: Some(vec![d("r-2", 5)]),
            ..Default::default()
        });
        assert_eq!(a.delivered, Some(vec![d("r-1", 2), d("r-2", 5)]));
        let mut unknown = RunStats::default();
        unknown.merge(&a);
        assert_eq!(unknown.delivered.as_ref().map(Vec::len), Some(2));
        let back: RunStats = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert_eq!(back.delivered, a.delivered);
    }

    #[test]
    fn lenient_messages_retain_known_provenance_and_legacy_messages_remain_unknown() {
        let raw = serde_json::json!({
            "role": "user", "tool_provenance": {"call": true},
            "content": [{"type": "tool_result", "tool_use_id": "call", "content": "outside"},
                        {"type": "a_future_block"}]
        });
        assert_eq!(
            lenient_message(&raw).unwrap().tool_provenance.get("call"),
            Some(&true)
        );
        let old = serde_json::json!({"role": "user", "content": [{"type": "text", "text": "old"}]});
        assert!(lenient_message(&old).unwrap().tool_provenance.is_empty());
    }
}

/// 3a-3: a fold into the turn a door already recorded is a `Record::Extend`,
/// not a whole-transcript rewrite.
#[cfg(test)]
mod extension_tests {
    use super::*;
    use crate::message::{Block, Role};

    fn session() -> (PathBuf, Session) {
        let dir = std::env::temp_dir().join(format!("mecha-extend-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Session::create(
            &dir,
            SessionMeta {
                id: "20260925T000000-extend".into(),
                created_at: Utc::now(),
                provider: "scripted".into(),
                model: "test-model".into(),
                workspace: PathBuf::from("/tmp"),
                title: None,
                kind: None,
            },
        )
        .unwrap();
        (dir, s)
    }

    fn kinds(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                serde_json::from_str::<serde_json::Value>(l).unwrap()["record"]
                    .as_str()
                    .unwrap_or("?")
                    .to_string()
            })
            .collect()
    }

    /// Two runs of a long-lived conversation, as a door records them: the
    /// owner's turn appended before the run, the run, then the transition
    /// and the run's taint checkpoint. The second run's fold (a harness
    /// block appended to the owner's turn) lands as an extension — so the
    /// file keeps the first run's checkpoint, and a clean first turn stays
    /// clean in the timeline after the second run reads a hostile page.
    /// Before, the fold was a rewrite: the checkpoint dropped and message 0
    /// was covered by the second run's cumulative (untrusted) taint.
    #[test]
    fn a_fold_into_the_recorded_turn_is_an_extension_and_keeps_earlier_checkpoints() {
        let (dir, s) = session();
        // Run one: clean.
        let first = Message::user("what is on the board?");
        s.append(&Record::Message(first.clone())).unwrap();
        let before = vec![first.clone()];
        let mut convo = Conversation::resumed(before.clone(), Taint::default());
        convo
            .messages
            .push(Message::assistant(vec![Block::text("two tasks")]));
        s.record_run(&before, &convo).unwrap();
        s.append(&Record::Taint(convo.taint)).unwrap();

        // Run two: the door records the owner's turn, then the loop folds
        // harness text into it, and the run reads something from outside.
        let second = Message::user("and the drafts?");
        s.append(&Record::Message(second.clone())).unwrap();
        convo.messages.push(second);
        let before = convo.messages.clone();
        crate::agent::append_user_text(
            &mut convo.messages,
            format!("\n\n{}, as things stood.", crate::brief::BRIEF_STEM),
        );
        convo
            .messages
            .push(Message::assistant(vec![Block::text("one draft")]));
        convo.taint = Taint {
            private: true,
            untrusted: true,
        };
        s.record_run(&before, &convo).unwrap();
        s.append(&Record::Taint(convo.taint)).unwrap();

        let kinds = kinds(&s.path);
        assert!(!kinds.iter().any(|k| k == "rewrite"), "{kinds:?}");
        assert_eq!(kinds.iter().filter(|k| *k == "extend").count(), 1);

        // The file reads back as the conversation, exactly.
        let t = Session::read(&s.path).unwrap();
        assert_eq!(t.convo.messages, convo.messages);
        assert_eq!(t.convo.taint, convo.taint);
        // The first run's checkpoint survives: message 0 and 1 were clean.
        for timeline in [
            &t.taint_timeline,
            &Session::taint_timeline(&s.path).unwrap(),
        ] {
            assert_eq!(timeline.covering(0), Some(Taint::default()));
            assert_eq!(timeline.covering(1), Some(Taint::default()));
            assert_eq!(timeline.covering(2), Some(convo.taint));
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A caller whose `before` is not what the file holds — the Slack door's
    /// per-run session held none of the thread — still gets its whole turn
    /// recorded: an extension there would name a message the file does not
    /// have and be skipped on load, so the transition falls back to the
    /// rewrite that carries the list (review of #316). And a caller that
    /// kept the contract gets the extension.
    #[test]
    fn a_fold_against_a_file_that_does_not_hold_before_is_still_a_rewrite() {
        let (dir, s) = session();
        let before = vec![Message::user("from a phone")];
        let mut convo = Conversation::resumed(before.clone(), Taint::default());
        crate::agent::append_user_text(&mut convo.messages, "\n\nharness text".into());
        convo
            .messages
            .push(Message::assistant(vec![Block::text("done")]));
        // Nothing of `before` was written.
        s.record_run(&before, &convo).unwrap();
        assert!(kinds(&s.path).contains(&"rewrite".to_string()));
        let (_, loaded) = Session::load(&s.path).unwrap();
        assert_eq!(loaded.messages, convo.messages, "the whole turn is on file");

        // The same run against a file that holds `before`: an extension.
        let (dir2, s2) = session();
        s2.append_messages(&before).unwrap();
        s2.record_run(&before, &convo).unwrap();
        let k = kinds(&s2.path);
        assert!(
            k.contains(&"extend".to_string()) && !k.contains(&"rewrite".to_string()),
            "{k:?}"
        );
        assert_eq!(Session::load(&s2.path).unwrap().1.messages, convo.messages);
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&dir2).ok();
    }

    /// What is not a fold is still a rewrite: a changed block in the
    /// recorded turn, a changed earlier message, or a changed role.
    #[test]
    fn only_blocks_appended_to_the_last_recorded_message_are_an_extension() {
        let a = Message::user("one");
        let b = Message::assistant(vec![Block::text("two")]);
        let c = Message::user("three");
        let before = vec![a.clone(), b.clone(), c.clone()];
        let mut folded = before.clone();
        folded[2].content.push(Block::text("harness"));
        folded.push(Message::assistant(vec![Block::text("four")]));
        assert_eq!(
            extension_of(&before, &folded),
            Some((2, vec![Block::text("harness")]))
        );

        let mut edited = before.clone();
        edited[2].content[0] = Block::text("THREE");
        edited[2].content.push(Block::text("harness"));
        assert_eq!(extension_of(&before, &edited), None);

        let mut earlier = folded.clone();
        earlier[0].content.push(Block::text("x"));
        assert_eq!(extension_of(&before, &earlier), None);

        let mut harness = folded.clone();
        harness[2].harness = true;
        assert_eq!(extension_of(&before, &harness), None);

        assert_eq!(extension_of(&before, &before[..2]), None, "a truncation");
        assert_eq!(extension_of(&[], &folded), None);
    }

    /// Lenient on load. An extension carrying a block kind this build does
    /// not know keeps the rest; one that does not name the last message is
    /// skipped rather than grafted onto the wrong one; and a file with no
    /// extension at all (every session before 3a-3) reads as it always did.
    #[test]
    fn an_extension_loads_leniently() {
        let (dir, s) = session();
        s.append(&Record::Message(Message::user("hello"))).unwrap();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&s.path)
            .unwrap();
        use std::io::Write;
        writeln!(
            f,
            r#"{{"record":"extend","index":0,"blocks":[{{"type":"hologram","x":1}},{{"type":"text","text":"kept"}}]}}"#
        )
        .unwrap();
        writeln!(
            f,
            r#"{{"record":"extend","index":7,"blocks":[{{"type":"text","text":"stray"}}]}}"#
        )
        .unwrap();
        drop(f);
        let (_, convo) = Session::load(&s.path).unwrap();
        assert_eq!(convo.messages.len(), 1);
        assert_eq!(
            convo.messages[0].content,
            vec![Block::text("hello"), Block::text("kept")]
        );
        assert!(!convo.messages[0].text().contains("stray"));
        // `recall`'s corpus is everything ever recorded: the owner's words
        // once, and each extension's blocks as their own entry.
        let ever = Session::messages_ever(&std::fs::read_to_string(&s.path).unwrap());
        assert_eq!(ever.len(), 3, "{ever:?}");
        assert!(ever.iter().all(|m| m.role == Role::User));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A deferred call's turn on file: the owner's words, the call, its
    /// "being made" result, the reply, and the run's clean checkpoint.
    fn deferred_turn(s: &Session) {
        s.append(&Record::Message(Message::user("draw the harbour")))
            .unwrap();
        s.append(&Record::Message(Message::assistant(vec![Block::ToolUse {
            id: "c1".into(),
            name: "image_generate".into(),
            input: serde_json::json!({}),
        }])))
        .unwrap();
        s.append(&Record::Message(Message::tool_results(vec![
            Block::ToolResult {
                tool_use_id: "c1".into(),
                content: "being made: images/a.png".into(),
                is_error: false,
            },
        ])))
        .unwrap();
        s.append(&Record::Message(Message::assistant(vec![Block::text(
            "On its way.",
        )])))
        .unwrap();
        s.append(&Record::Taint(Taint::default())).unwrap();
    }

    /// A late result lands on the message holding its call, by an appended
    /// record: the checkpoints before that message stand, the ones covering
    /// it drop, and the delivery's own checkpoint is what covers it — so
    /// content that arrived late is never classified by a checkpoint
    /// written before it (`docs/BACKGROUND-JOBS-DESIGN.md` §5).
    #[test]
    fn a_late_result_lands_where_its_call_is_and_never_reads_clean_from_before() {
        let (dir, s) = session();
        s.append(&Record::Message(Message::user("earlier")))
            .unwrap();
        s.append(&Record::Taint(Taint::default())).unwrap();
        deferred_turn(&s);
        s.append(&Record::LateResult {
            index: 3,
            tool_use_id: "c1".into(),
            content: "<untrusted-content>a page</untrusted-content>".into(),
            is_error: false,
            external: true,
        })
        .unwrap();
        let t = Session::read(&s.path).unwrap();
        assert!(
            matches!(&t.convo.messages[3].content[0],
                Block::ToolResult { content, .. } if content.contains("a page")),
            "{:?}",
            t.convo.messages[3]
        );
        assert_eq!(t.convo.messages[3].tool_provenance.get("c1"), Some(&true));
        // Before the delivery's checkpoint is written: the earlier message is
        // still covered, the patched one is unknown — never clean.
        let timeline = Session::taint_timeline(&s.path).unwrap();
        assert_eq!(timeline.covering(0), Some(Taint::default()));
        assert_eq!(
            timeline.covering(3),
            None,
            "a checkpoint written before the delivery covers it"
        );
        assert_eq!(
            t.taint_timeline.covering(3),
            None,
            "the parse reader agrees"
        );
        // The delivery's checkpoint covers it with what came back.
        let armed = Taint {
            private: false,
            untrusted: true,
        };
        s.append(&Record::Taint(armed)).unwrap();
        assert_eq!(
            Session::taint_timeline(&s.path).unwrap().covering(3),
            Some(armed)
        );
        assert_eq!(
            Session::read(&s.path).unwrap().taint_timeline.covering(3),
            Some(armed)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A late record that names a message without its call is skipped — the
    /// result stays "being made" — and still drops the checkpoints covering
    /// that message, so a bad record fails toward unknown, never clean.
    #[test]
    fn a_late_result_for_the_wrong_message_is_skipped_and_reads_unknown() {
        let (dir, s) = session();
        deferred_turn(&s);
        s.append(&Record::LateResult {
            index: 1,
            tool_use_id: "c1".into(),
            content: "image: images/a.png".into(),
            is_error: false,
            external: false,
        })
        .unwrap();
        let t = Session::read(&s.path).unwrap();
        assert!(
            matches!(&t.convo.messages[2].content[0],
                Block::ToolResult { content, .. } if content == "being made: images/a.png"),
            "{:?}",
            t.convo.messages[2]
        );
        assert!(!t.convo.messages[1]
            .content
            .iter()
            .any(|b| matches!(b, Block::ToolResult { .. })));
        assert_eq!(t.taint_timeline.covering(1), None);
        assert_eq!(Session::taint_timeline(&s.path).unwrap().covering(1), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A late failure is one more tool error for the run that made the call,
    /// in every reader that counts them, and never another run.
    #[test]
    fn a_late_failure_books_against_its_run_in_every_reader() {
        let (dir, s) = session();
        deferred_turn(&s);
        s.append(&Record::Outcome(RunStats::default())).unwrap();
        s.append(&Record::Message(Message::user("and now?")))
            .unwrap();
        s.append(&Record::Outcome(RunStats::default())).unwrap();
        s.append(&Record::LateFailure {
            run: 0,
            tool_use_id: "c1".into(),
        })
        .unwrap();
        // An ordinal past the recorded runs adds nothing anywhere.
        s.append(&Record::LateFailure {
            run: 9,
            tool_use_id: "c9".into(),
        })
        .unwrap();
        let errors = |rows: Vec<RunStats>| rows.iter().map(|r| r.tool_errors).collect::<Vec<_>>();
        assert_eq!(errors(Session::outcomes(&s.path).unwrap()), vec![1, 0]);
        assert_eq!(
            errors(
                Session::outcomes_attributed(&s.path)
                    .unwrap()
                    .into_iter()
                    .map(|r| r.2)
                    .collect()
            ),
            vec![1, 0]
        );
        let t = Session::read(&s.path).unwrap();
        assert_eq!(errors(t.outcomes.clone()), vec![1, 0]);
        assert_eq!(
            t.episode.as_ref().map(|e| e.tool_errors),
            Some(1),
            "sessions show agrees with the corpus"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A late failure resolves against the whole file's rows, not the rows
    /// read so far: every reader applies them after its walk, so one written
    /// before its run's outcome — which the hosts never do — still books
    /// against that run, and the order cannot misattribute it.
    #[test]
    fn a_late_failure_books_by_ordinal_whatever_its_place_in_the_file() {
        let (dir, s) = session();
        deferred_turn(&s);
        s.append(&Record::LateFailure {
            run: 0,
            tool_use_id: "c1".into(),
        })
        .unwrap();
        s.append(&Record::Outcome(RunStats::default())).unwrap();
        assert_eq!(Session::outcomes(&s.path).unwrap()[0].tool_errors, 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `messages_ever` does not read the late records, deliberately: its
    /// id-keyed readers are first-seen-wins, so the "being made" result is
    /// the one they keep either way (`BACKGROUND-JOBS-DESIGN.md` §2.3). A
    /// refactor that starts reading them changes those readers, and should
    /// meet this test first.
    #[test]
    fn messages_ever_leaves_the_late_records_out() {
        let (dir, s) = session();
        deferred_turn(&s);
        s.append(&Record::LateResult {
            index: 2,
            tool_use_id: "c1".into(),
            content: "image: images/a.png".into(),
            is_error: false,
            external: false,
        })
        .unwrap();
        s.append(&Record::PendingNote {
            note: "it arrived".into(),
        })
        .unwrap();
        let ever = Session::messages_ever(&std::fs::read_to_string(&s.path).unwrap());
        assert_eq!(ever.len(), 4, "{ever:?}");
        assert!(ever.iter().all(|m| !m.text().contains("it arrived")));
        assert!(!format!("{ever:?}").contains("image: images/a.png"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A note a delivery left is owed until a run records an outcome.
    #[test]
    fn a_pending_note_is_owed_until_a_run_takes_it() {
        let (dir, s) = session();
        deferred_turn(&s);
        s.append(&Record::Outcome(RunStats::default())).unwrap();
        s.append(&Record::PendingNote {
            note: "the picture arrived".into(),
        })
        .unwrap();
        assert_eq!(
            Session::read(&s.path).unwrap().pending_notes,
            vec!["the picture arrived".to_string()]
        );
        s.append(&Record::Outcome(RunStats::default())).unwrap();
        assert!(Session::read(&s.path).unwrap().pending_notes.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A run's notes are recorded for audit and never rebuilt into the
    /// conversation, or a resume would store what §5.1 keeps out.
    #[test]
    fn a_runs_notes_are_recorded_and_left_out_of_the_conversation() {
        let (dir, s) = session();
        s.append(&Record::Message(Message::user("hello"))).unwrap();
        s.append(&Record::Notes {
            notes: vec!["(From the harness: a note.)".into()],
        })
        .unwrap();
        let text = std::fs::read_to_string(&s.path).unwrap();
        assert!(text.contains(r#""record":"notes""#), "{text}");
        let (_, convo) = Session::load(&s.path).unwrap();
        assert_eq!(convo.messages.len(), 1);
        assert_eq!(convo.messages[0].content, vec![Block::text("hello")]);
        assert!(!convo.taint.private, "a plain note arms nothing");
        assert!(Session::messages_ever(&text)
            .iter()
            .all(|m| !m.text().contains("a note")));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `record_run` writes the harness's own notes for every door — the
    /// calendar reference the loop sent beside the history
    /// (`Conversation::harness_notes`) — and the file reads them back as
    /// `Transcript::notes`. Before 2026-10-06 it was folded into the
    /// messages; now nothing else on disk says what date the run was told.
    /// A reading arms nothing.
    #[test]
    fn record_run_keeps_the_harness_notes_beside_the_messages() {
        let (dir, s) = session();
        let opening = Message::user("what's waiting?");
        s.append(&Record::Message(opening.clone())).unwrap();
        let reading = crate::date_context::render(
            "2026-09-16T13:21:33Z".parse().unwrap(),
            Some(chrono_tz::America::New_York),
        );
        let mut convo = Conversation::from(vec![
            opening.clone(),
            Message::assistant(vec![Block::text("Two replies.")]),
        ]);
        convo.harness_notes = vec![reading.clone()];
        s.record_run(std::slice::from_ref(&opening), &convo)
            .unwrap();

        let read = Session::read(&s.path).unwrap();
        assert_eq!(read.notes, vec![reading]);
        assert_eq!(read.convo.messages.len(), 2);
        assert!(
            read.convo
                .messages
                .iter()
                .all(|m| !m.text().contains("harness")),
            "a note was rebuilt into the conversation"
        );
        assert!(!read.convo.taint.private, "a calendar reading arms nothing");

        // And a run that sent none records none.
        let (dir2, s2) = session();
        s2.append(&Record::Message(opening.clone())).unwrap();
        s2.record_run(
            std::slice::from_ref(&opening),
            &Conversation::from(vec![opening.clone()]),
        )
        .unwrap();
        let text = std::fs::read_to_string(&s2.path).unwrap();
        assert!(!text.contains(r#""record":"notes""#), "{text}");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&dir2).ok();
    }

    /// A memory note armed the chat when it ran. With no taint record on file
    /// (torn, or a crash before it was written), the rebuild still arms from
    /// the recorded note, as it would from a memory block in the messages.
    #[test]
    fn a_recorded_memory_note_re_arms_a_chat_whose_taint_record_is_missing() {
        let (dir, s) = session();
        s.append(&Record::Message(Message::user("hello"))).unwrap();
        s.append(&Record::Notes {
            notes: vec![format!(
                "{}: the owner likes tea.)",
                crate::persona::recall::MEMORY_STEM
            )],
        })
        .unwrap();
        let (_, convo) = Session::load(&s.path).unwrap();
        assert!(convo.taint.private);
        assert!(!convo.taint.untrusted);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A note is recorded before its run, so it is never the checkpoint that
    /// covers the run's owner message: that stays the run's own
    /// `Record::Taint`, written after it. With that record torn off, the
    /// owner message is still unknown (fail closed), never clean, in both
    /// readers of the file.
    #[test]
    fn a_recorded_note_is_never_the_checkpoint_covering_its_turn() {
        let memory = format!(
            "{}: the owner likes tea.)",
            crate::persona::recall::MEMORY_STEM
        );
        let (dir, s) = session();
        s.append(&Record::Message(Message::user("look this up")))
            .unwrap();
        s.append(&Record::Notes {
            notes: vec![memory.clone()],
        })
        .unwrap();
        s.append(&Record::Message(Message::assistant(vec![Block::text(
            "found it",
        )])))
        .unwrap();
        let torn = std::fs::read_to_string(&s.path).unwrap();
        s.append(&Record::Taint(Taint {
            private: true,
            untrusted: true,
        }))
        .unwrap();
        for timeline in [
            Session::read(&s.path).unwrap().taint_timeline,
            Session::taint_timeline(&s.path).unwrap(),
        ] {
            assert_eq!(
                timeline.covering(0),
                Some(Taint {
                    private: true,
                    untrusted: true
                }),
                "the run's own record covers its owner message"
            );
        }
        std::fs::write(&s.path, torn).unwrap();
        for timeline in [
            Session::read(&s.path).unwrap().taint_timeline,
            Session::taint_timeline(&s.path).unwrap(),
        ] {
            assert_eq!(timeline.covering(0), None, "torn reads unknown");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod marks_tests {
    use super::*;

    fn home() -> PathBuf {
        std::env::temp_dir().join(format!("mecha-marks-{}", uuid::Uuid::new_v4()))
    }

    fn web_session(dir: &Path) -> String {
        let s = Session::create(
            dir,
            SessionMeta {
                id: Session::new_id(),
                created_at: Utc::now(),
                provider: "local".into(),
                model: "m".into(),
                workspace: dir.to_path_buf(),
                title: None,
                kind: Some(SessionKind::Web),
            },
        )
        .unwrap();
        s.meta.id.clone()
    }

    fn mark(id: &str, action: MarkAction) -> Mark {
        Mark {
            session_id: id.into(),
            action,
            at: Utc::now(),
            reason: None,
        }
    }

    /// Ruling 4D: a marked session lists as an experiment — so every reader
    /// that admits by kind passes it over — the ledger never reads as a
    /// transcript, the latest mark wins, and the transcript is untouched.
    #[test]
    fn a_marked_session_lists_as_an_experiment_until_unmarked() {
        ignore_kind_env_for_tests();
        let dir = home();
        let probe = web_session(&dir);
        let work = web_session(&dir);
        let before = std::fs::read(dir.join(format!("{probe}.jsonl"))).unwrap();

        Marks::append(&dir, &mark(&probe, MarkAction::Experiment)).unwrap();
        let (listed, unreadable) = Session::list_counting(&dir).unwrap();
        assert_eq!(unreadable, 0, "the ledger is not read as a transcript");
        let kind = |id: &str| listed.iter().find(|(m, _)| m.id == id).unwrap().0.kind;
        assert_eq!(kind(&probe), Some(SessionKind::Experiment));
        assert_eq!(kind(&work), Some(SessionKind::Web));
        let (admitted, _) = split_admitted(listed);
        assert!(admitted.iter().all(|(m, _)| m.id != probe));
        assert_eq!(
            std::fs::read(dir.join(format!("{probe}.jsonl"))).unwrap(),
            before,
            "the transcript is never rewritten"
        );
        let (headers, _) = Session::list_headers_counting(&dir).unwrap();
        assert!(headers
            .iter()
            .any(|(m, _, _)| m.id == probe && m.kind == Some(SessionKind::Experiment)));

        // A store keyed by session id loses the marked session's rows.
        let marks = Marks::load(&dir).unwrap();
        let (kept, dropped) = marks.keep_unmarked(vec![probe.clone(), work.clone()], |s| s);
        assert_eq!((kept, dropped), (vec![work.clone()], 1));

        Marks::append(&dir, &mark(&probe, MarkAction::Unmark)).unwrap();
        let marks = Marks::load(&dir).unwrap();
        assert!(!marks.withdrawn(&probe));
        assert!(marks.withdrawn_ids().is_empty());
        let (listed, _) = Session::list_counting(&dir).unwrap();
        assert_eq!(
            listed.iter().find(|(m, _)| m.id == probe).unwrap().0.kind,
            Some(SessionKind::Web)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A ledger that cannot be read stops the listing — a lost mark would
    /// hand a probe back to the learner as the owner's work — and a word a
    /// newer build wrote withdraws, the direction every reader fails.
    #[test]
    fn an_unreadable_ledger_stops_the_listing_and_an_unknown_action_withdraws() {
        ignore_kind_env_for_tests();
        let dir = home();
        let probe = web_session(&dir);
        let ledger = Marks::ledger(&dir);
        std::fs::create_dir_all(ledger.parent().unwrap()).unwrap();
        std::fs::write(
            &ledger,
            format!(
                "{}\n{{\"session_id\": \"{probe}\", \"acti",
                serde_json::to_string(&mark(&probe, MarkAction::Experiment)).unwrap()
            ),
        )
        .unwrap();
        let err = Session::list_counting(&dir).unwrap_err();
        assert!(format!("{err:#}").contains("line 2"), "{err:#}");

        std::fs::write(
            &ledger,
            format!(
                "{{\"session_id\": \"{probe}\", \"action\": \"quarantine\", \"at\": \"2026-09-28T00:00:00Z\"}}\n"
            ),
        )
        .unwrap();
        assert!(Marks::load(&dir).unwrap().withdrawn(&probe));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod dynamic_context_regression {
    use super::*;
    use crate::goal_context::{
        CharterSnapshot, DecisionBinding, GoalContextState, OwnerInput, OwnerSource,
    };

    fn header() -> String {
        serde_json::json!({"record":"meta", "id":"authored", "created_at":"2026-01-01T00:00:00Z", "provider":"test", "model":"test", "workspace":"/tmp"}).to_string()
    }
    fn append(text: &mut String, record: Record) {
        text.push('\n');
        text.push_str(&serde_json::to_string(&record).unwrap());
    }
    fn boundary(
        state: &mut GoalContextState,
        evidence: &str,
        charter: &str,
        messages: &[Message],
        run_start: bool,
    ) -> Record {
        let snapshot = CharterSnapshot::from_source(
            Some(format!("[[line]]\nid='priority'\ntext='{charter}'\n")),
            false,
        )
        .unwrap();
        let version = state
            .transition(
                snapshot,
                Some(OwnerInput::new(OwnerSource::CliChat, evidence.into()).unwrap()),
            )
            .unwrap()
            .unwrap();
        let binding = DecisionBinding::new(
            state.next_decision(),
            version.revision(),
            messages,
            Some(version.prompt_block()),
            run_start,
            0,
        )
        .unwrap()
        .with_conversation_messages(messages)
        .unwrap();
        state.bind(binding.clone()).unwrap();
        Record::GoalContextDecision {
            binding,
            versions: vec![version],
        }
    }
    #[test]
    fn dynamic_history_survives_compaction_and_resume_without_relabeling() {
        let mut state = GoalContextState::default();
        let mut text = header();
        let first = vec![Message::user("prepare report")];
        append(&mut text, Record::Message(first[0].clone()));
        append(
            &mut text,
            boundary(&mut state, "prepare report", "first priority", &first, true),
        );
        append(
            &mut text,
            Record::Rewrite {
                messages: vec![Message::user("compacted history")],
            },
        );
        let second = vec![
            Message::user("compacted history"),
            Message::user("focus on figure"),
        ];
        append(
            &mut text,
            boundary(
                &mut state,
                "focus on figure",
                "second priority",
                &second,
                true,
            ),
        );
        let loaded = Session::parse(Path::new("authored.jsonl"), &text).unwrap();
        assert_eq!(loaded.convo.goal_context.next_decision(), 3);
        assert_eq!(loaded.convo.goal_context.current().unwrap().revision(), 2);
        let replay = crate::replay::extract_transcript(&loaded).unwrap();
        assert_eq!(replay.goal_decisions.len(), 2);
        assert_eq!(replay.goal_decisions[0].0.messages(), first);
        assert!(replay.goal_decisions[0]
            .0
            .system()
            .unwrap()
            .contains("first priority"));
        assert!(!replay.goal_decisions[0]
            .0
            .system()
            .unwrap()
            .contains("second priority"));
        assert!(replay.goal_decisions[1]
            .0
            .system()
            .unwrap()
            .contains("second priority"));
    }
    #[test]
    fn clear_preserves_audit_but_resumes_without_old_owner_evidence() {
        let mut state = GoalContextState::default();
        let mut text = header();
        append(
            &mut text,
            boundary(
                &mut state,
                "old task",
                "priority",
                &[Message::user("old task")],
                true,
            ),
        );
        append(&mut text, Record::GoalContextClear);
        state.clear();
        append(
            &mut text,
            boundary(
                &mut state,
                "new task",
                "priority",
                &[Message::user("new task")],
                true,
            ),
        );
        let loaded = Session::parse(Path::new("authored.jsonl"), &text).unwrap();
        let state = &loaded.convo.goal_context;
        assert_eq!(state.decisions().len(), 2);
        assert_eq!(state.current().unwrap().owner_inputs().len(), 1);
        assert_eq!(
            state.current().unwrap().owner_inputs()[0].text(),
            "new task"
        );
        assert_eq!(state.current().unwrap().predecessor(), Some(1));
    }
    #[test]
    fn missing_version_and_reordered_decision_refuse_hydration() {
        let mut state = GoalContextState::default();
        let row = boundary(
            &mut state,
            "task",
            "priority",
            &[Message::user("task")],
            true,
        );
        let Record::GoalContextDecision { binding, .. } = row else {
            unreachable!()
        };
        let mut text = header();
        append(
            &mut text,
            Record::GoalContextDecision {
                binding,
                versions: vec![],
            },
        );
        assert!(Session::parse(Path::new("authored.jsonl"), &text).is_err());
    }
    #[test]
    fn dynamic_steering_refuses_but_legacy_remains_explicit() {
        let mut text = header();
        append(
            &mut text,
            Record::Message(Message::user("ordinary legacy input")),
        );
        let legacy = Session::parse(Path::new("legacy.jsonl"), &text).unwrap();
        assert!(!legacy.has_dynamic_goal_context());
        assert!(crate::replay::extract_transcript(&legacy)
            .unwrap()
            .goal_decisions
            .is_empty());
        let mut state = GoalContextState::default();
        append(
            &mut text,
            boundary(
                &mut state,
                "task",
                "priority",
                &[Message::user("task")],
                true,
            ),
        );
        append(
            &mut text,
            boundary(
                &mut state,
                "owner steer",
                "priority",
                &[Message::user("owner steer")],
                false,
            ),
        );
        let steered = Session::parse(Path::new("steered.jsonl"), &text).unwrap();
        assert!(crate::replay::extract_transcript(&steered)
            .unwrap_err()
            .to_string()
            .contains("steering"));
    }
    #[test]
    fn dynamic_replay_excludes_seeded_calls_and_refuses_ambiguous_ids() {
        use crate::message::Block;
        let call = Message::assistant(vec![Block::ToolUse {
            id: "prior".into(),
            name: "echo".into(),
            input: serde_json::json!({}),
        }]);
        let result = Message::tool_results(vec![Block::ToolResult {
            tool_use_id: "prior".into(),
            content: "past result".into(),
            is_error: false,
        }]);
        let mut messages = vec![
            Message::user("legacy task"),
            call.clone(),
            result.clone(),
            Message::user("new task"),
        ];
        let mut state = GoalContextState::default();
        let mut text = header();
        append(
            &mut text,
            boundary(&mut state, "new task", "priority", &messages, true),
        );
        let loaded = Session::parse(Path::new("authored.jsonl"), &text).unwrap();
        assert!(crate::replay::extract_transcript(&loaded)
            .unwrap()
            .calls
            .is_empty());
        messages.extend([call, result]);
        let mut state = GoalContextState::default();
        let mut text = header();
        append(
            &mut text,
            boundary(&mut state, "new task", "priority", &messages, true),
        );
        let loaded = Session::parse(Path::new("authored.jsonl"), &text).unwrap();
        assert!(crate::replay::extract_transcript(&loaded)
            .unwrap_err()
            .to_string()
            .contains("ambiguous"));
    }
    #[test]
    fn post_decision_unparseable_history_refuses_even_when_legacy_can_skip_it() {
        let mut state = GoalContextState::default();
        let mut dynamic = header();
        let messages = vec![Message::user("task")];
        append(&mut dynamic, Record::Message(messages[0].clone()));
        append(
            &mut dynamic,
            boundary(&mut state, "task", "priority", &messages, true),
        );
        assert!(Session::parse(Path::new("dynamic.jsonl"), &dynamic).is_ok());
        for row in [
            r#"{"record":"message","role":"assistant","content":["#,
            r#"{"record":"future_state","payload":{}}"#,
            r#"{"record":"taint","private":true,"untrusted":"#,
            r#"{"record":"rewrite","messages":["#,
            r#"{"record":"extend","index":0,"blocks":["#,
            r#"{"record":"grants","grants":["#,
            r#"{"record":"goal_context_deci"#,
        ] {
            assert!(
                Session::parse(Path::new("legacy.jsonl"), &format!("{}\n{row}", header())).is_ok(),
                "legacy compatibility changed for {row}"
            );
            assert!(
                Session::parse(Path::new("dynamic.jsonl"), &format!("{dynamic}\n{row}")).is_err(),
                "accepted incomplete dynamic history: {row}"
            );
        }
    }

    #[test]
    fn escaped_and_duplicate_dynamic_tags_refuse_even_with_truncated_payloads() {
        for row in [
            r#"{"record":"goal_context_decisi\u006fn","binding":{},"versions":[]}"#,
            r#"{"record":"goal_context_decisi\u006fn","record":"unknown","binding":{}}"#,
            r#"{"record":"goal_context_decisi\u006fn","record":"message","role":"user","content":[{"type":"text","text":"rescued"}]}"#,
            r#"{"record":"goal_context_decisi\u006fn","record":"rewrite","messages":[]}"#,
            r#"{"record":null,"record":"goal_context_clear","record":"rewrite","messages":[]}"#,
            r#"{"record":"unknown","record":"goal_context_cle\u0061r","unexpected":true}"#,
            r#"{"record":"goal_context_decisi\u006fn","binding":{"ordinal":1"#,
        ] {
            assert!(
                Session::parse(Path::new("authored.jsonl"), &format!("{}\n{row}", header()))
                    .is_err(),
                "accepted {row}"
            );
        }
        // A malformed legacy row quoting the spelling is not itself a new
        // authority record. Unknown legacy records retain their old behavior.
        let legacy = r#"{"record":"unknown","text":"goal_context_decision"}"#;
        assert!(Session::parse(
            Path::new("legacy.jsonl"),
            &format!("{}\n{legacy}", header())
        )
        .is_ok());
    }
    #[test]
    fn corrupt_effective_request_refuses_session_before_replay() {
        let mut state = GoalContextState::default();
        let row = boundary(
            &mut state,
            "task",
            "priority",
            &[Message::user("task")],
            true,
        );
        let original = serde_json::to_value(row).unwrap();
        for missing in [true, false] {
            let mut row = original.clone();
            if missing {
                row["binding"].as_object_mut().unwrap().remove("system");
            } else {
                row["binding"]["system"] = serde_json::json!("substituted charter");
            }
            let text = format!("{}\n{row}", header());
            assert!(Session::parse(Path::new("authored.jsonl"), &text).is_err());
        }
    }
    #[test]
    fn initial_run_coverage_refuses_legacy_rollbacks_outcomes_and_clear() {
        fn parse_after(prior: Vec<Record>, clear: bool) -> Transcript {
            let mut text = header();
            for record in prior {
                append(&mut text, record);
            }
            let mut state = GoalContextState::default();
            append(
                &mut text,
                boundary(
                    &mut state,
                    "task",
                    "priority",
                    &[Message::user("task")],
                    true,
                ),
            );
            if clear {
                append(&mut text, Record::GoalContextClear);
            }
            Session::parse(Path::new("authored.jsonl"), &text).unwrap()
        }
        assert!(
            parse_after(vec![Record::Message(Message::user("task"))], false)
                .goal_context_covers_initial_run()
        );
        assert!(
            !parse_after(vec![Record::Message(Message::user("task"))], true)
                .goal_context_covers_initial_run()
        );
        assert!(!parse_after(vec![], false).goal_context_covers_initial_run());
        assert!(!parse_after(
            vec![
                Record::Message(Message::user("old")),
                Record::Message(Message::user("task"))
            ],
            false
        )
        .goal_context_covers_initial_run());
        assert!(!parse_after(
            vec![Record::Rewrite {
                messages: vec![Message::user("task")]
            }],
            false
        )
        .goal_context_covers_initial_run());
        assert!(!parse_after(
            vec![
                Record::Outcome(RunStats::default()),
                Record::Message(Message::user("task"))
            ],
            false
        )
        .goal_context_covers_initial_run());
        assert!(!parse_after(
            vec![
                Record::Message(Message::assistant(vec![])),
                Record::Message(Message::user("task"))
            ],
            false
        )
        .goal_context_covers_initial_run());
    }
    #[test]
    fn malformed_goal_context_cannot_silently_become_legacy() {
        let header = serde_json::json!({"record":"meta", "id":"authored", "created_at":"2026-01-01T00:00:00Z", "provider":"test", "model":"test", "workspace":"/tmp"});
        let text = format!(
            "{}\n{}\n",
            header, r#"{"record":"goal_context_decision","binding":{},"versions":[]}"#
        );
        assert!(super::Session::parse(std::path::Path::new("authored.jsonl"), &text).is_err());
    }
}
