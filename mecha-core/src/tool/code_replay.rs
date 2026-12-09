//! One stored program, read back and run again from its record
//! (`CODE-MODE-DESIGN.md` §7, "Replaying one program").
//!
//! A session already holds everything a program was: its source and what it
//! printed are in the transcript, and every read it made is a
//! [`ProgramCall`] whose bytes are in [`record::Store`]. This module is the
//! two readers over that: [`stored`], one row per `code` call, and
//! [`replay`], which runs a row's source in the worker and answers each of
//! its host calls from the record and from nowhere else.
//!
//! - **Nothing live is reached.** The host here holds no registry: a call
//!   is answered with the recorded bytes of the next recorded call when the
//!   tool and the input are the same, and refused otherwise. A replay
//!   against live tools would read a tree and a mailbox that have both moved
//!   since, and a difference would say nothing about the program.
//! - **Four outcomes, kept apart.** [`Verdict::Reproduced`]: it printed
//!   what the transcript holds. [`Verdict::ReproducedToTheCut`]: the
//!   transcript holds only part of the result, and the replay agrees with
//!   that part. [`Verdict::Diverged`]: it ran from the
//!   record and printed something else. [`Verdict::NotReplayable`]: the
//!   record cannot answer for it, with the reason by name. A program that
//!   could not be replayed is never counted as one that diverged, and
//!   neither is ever counted as reproduced. A verdict says what
//!   was returned; [`Replay::unrecorded`] and [`Replay::unused`] say whether
//!   the record answered every call, which a matching result does not prove.
//! - **A model pass is not replayed.** `llm_query` and `llm_map` ask a
//!   model, whose answer no record here holds; a program that asks is
//!   [`Why::ModelPass`], and no pass is sent.
//!
//! What a replay cannot restore is said rather than hidden: the set of tools
//! the original run admitted is not on record, so [`reach`] rebuilds it from
//! the tools the session's programs are recorded calling, and a call the
//! gate refused left no record, so a replay refuses it in other words.

use super::record::{Bytes, ProgramCall};
use super::{
    describe, Admission, BytePool, CodeTool, EffectClass, HostAnswer, HostCalls, HostLimits,
    HostRequest, PassAnswer, NAME,
};
use crate::interpreter::Interpreter;
use crate::message::{Block, Message};
use crate::tool::{Capabilities, ToolOutput};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

/// One `code` call a session recorded, with its result.
#[derive(Debug, Clone)]
pub struct Stored {
    /// The `tool_use` id of the `code` call.
    pub call: String,
    /// The program's source, as the model wrote it.
    pub source: String,
    /// The library definitions the run carried, which ran ahead of the
    /// source ([`Carried::prelude`](super::library::Carried::prelude)).
    /// Empty when it carried none. Kept apart from the source so a replay
    /// counts a traceback's lines as the run did.
    pub prelude: String,
    /// The call's result as the transcript holds it: what the model was
    /// shown, which the loop may have cut or wrapped.
    pub printed: String,
    /// The result was an error: the program raised, or never ran.
    pub is_error: bool,
    /// The host calls it made that ran, in the order it made them. A call
    /// carried up from a subagent's program is not this program's.
    pub reads: Vec<ProgramCall>,
}

/// Every `code` call in `messages` that has a result, in order, each with
/// its own calls out of `reads` (a session's [`record::ever`]).
///
/// [`record::ever`]: super::record::ever
pub fn stored(messages: &[Message], reads: &[ProgramCall]) -> Vec<Stored> {
    let mut sources: BTreeMap<&str, &str> = BTreeMap::new();
    let mut rows = Vec::new();
    for block in messages.iter().flat_map(|m| m.content.iter()) {
        match block {
            Block::ToolUse { id, name, input } if name == NAME => {
                if let Some(src) = input.get("program").and_then(|v| v.as_str()) {
                    sources.insert(id, src);
                }
            }
            Block::ToolResult {
                tool_use_id,
                content,
                is_error,
                ..
            } => {
                if let Some(source) = sources.remove(tool_use_id.as_str()) {
                    rows.push(Stored {
                        call: tool_use_id.clone(),
                        source: source.to_string(),
                        prelude: String::new(),
                        printed: content.clone(),
                        is_error: *is_error,
                        reads: reads
                            .iter()
                            .filter(|r| r.under.is_none() && r.code == *tool_use_id)
                            .cloned()
                            .collect(),
                    });
                }
            }
            _ => {}
        }
    }
    rows
}

/// The tools a replayed program of a session may name: those its programs
/// are recorded calling, and `offered` (the session's own tool list) cut to
/// the two file reads, which a program reaches through `open()` and
/// `os.listdir` without naming them. The admitted set itself was never
/// recorded, so this is the narrowest set the record supports: a name
/// outside it raises `NameError` in the replay as an unadmitted one did.
pub fn reach<'a>(
    reads: &[ProgramCall],
    offered: impl IntoIterator<Item = &'a str>,
) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = reads.iter().map(|r| r.tool.clone()).collect();
    names.extend(
        offered
            .into_iter()
            .filter(|n| matches!(*n, "fs_read" | "fs_list"))
            .map(str::to_string),
    );
    names
}

/// Why the record cannot answer for a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// A read's bytes are not in the store: the session was forgotten, or
    /// the record names no blob.
    BytesMissing,
    /// The store holds other bytes at a read's address.
    BytesMismatched,
    /// The program asked a model (`llm_query`, `llm_map`).
    ModelPass,
    /// The interpreter could not run it at all.
    Interpreter,
    /// The recorded result is the gate's refusal of the `code` call: no
    /// program ran, so there is nothing to run again.
    NeverRan,
    /// The run carried library functions and one is no longer kept, or
    /// the store they are kept in could not be read: the program cannot
    /// run after the definitions it ran after.
    LibraryGone,
}

impl Why {
    pub fn as_str(&self) -> &'static str {
        match self {
            Why::LibraryGone => "library-gone",
            Why::BytesMissing => "bytes-missing",
            Why::BytesMismatched => "bytes-mismatched",
            Why::ModelPass => "model-pass",
            Why::Interpreter => "interpreter",
            Why::NeverRan => "never-ran",
        }
    }
}

/// What one replay found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// It returned what the transcript holds, whole.
    Reproduced,
    /// The transcript holds only part of the result, because the original
    /// call's budget cut its end or dropped a traceback's middle frames, and
    /// the replay's result agrees with every part it holds.
    ReproducedToTheCut,
    /// It ran from its record and returned something else.
    Diverged,
    NotReplayable(Why),
}

/// One replay: the verdict, and what a reader needs to see why.
#[derive(Debug, Clone)]
pub struct Replay {
    pub verdict: Verdict,
    /// What the replayed program printed; empty when it did not run.
    pub printed: String,
    /// Calls the program made that the record did not hold next: refused,
    /// never answered from anywhere else.
    pub unrecorded: usize,
    /// Recorded calls the program never asked for.
    pub unused: usize,
}

/// How the gate's refusals of a call begin (`Decision::Deny`, `Blocked`, a
/// hook): a `code` call that ended on one ran no program.
const REFUSALS: [&str; 3] = [
    crate::experiment::DENIED_PREFIX,
    "Blocked by policy:",
    "Blocked by a hook:",
];

/// The loop's prefix on a result past its call's share of the output budget
/// (`render`): a replay runs under no budget, so the recorded result is
/// compared without it.
const OVER_BUDGET: &str = "[this program's result is ";

/// Where the loop's own cut of a long result begins: the text before it is
/// the head of what the program returned.
const CUT: &str = crate::tool::CAP_MARKER;

/// Whether a replay's result is the recorded one. The recorded text is what
/// the model was shown, which the loop made from the program's result in
/// three steps, undone here in reverse: the untrusted-content envelope
/// around a result that read outside bytes (outermost), its cut of a long
/// result, and the over-budget line `render` put first. A cut result holds
/// only its head, so it can be matched only as far as the cut, which
/// [`Verdict::ReproducedToTheCut`] says rather than calling it whole.
///
/// The cut is taken at the first cut notice in the text. A program that
/// printed such a notice itself (one reading a transcript) is matched only
/// up to its own, the one way this can call a divergence a match.
fn same(recorded: &str, replayed: &str) -> Option<Verdict> {
    if recorded == replayed {
        return Some(Verdict::Reproduced);
    }
    let recorded = crate::outbox_source::unwrap_untrusted(recorded);
    if recorded == replayed {
        return Some(Verdict::Reproduced);
    }
    let (head, cut) = match recorded.find(CUT) {
        // The blank line before the notice is the loop's; trimming a
        // newline of the program's own with it only shortens the head.
        Some(at) => (recorded[..at].trim_end_matches('\n'), true),
        None => (recorded, false),
    };
    let body = match head.strip_prefix(OVER_BUDGET) {
        Some(rest) => rest.split_once('\n')?.1,
        None => head,
    };
    // A long traceback lost its middle frames to the original call's budget
    // (`trim_traceback`), which a replay under none keeps: what stands
    // before the notice must open the replay's result and what stands after
    // must close it (or, when the loop also cut it, follow).
    if let Some((before, after)) = around_dropped_frames(body) {
        let rest = replayed.strip_prefix(before)?;
        let closes = match cut {
            false => rest.ends_with(after),
            true => rest.contains(after),
        };
        return closes.then_some(Verdict::ReproducedToTheCut);
    }
    match cut {
        false => (body == replayed).then_some(Verdict::Reproduced),
        true => replayed
            .starts_with(body)
            .then_some(Verdict::ReproducedToTheCut),
    }
}

/// `text` on either side of `trim_traceback`'s one line, when it has one:
/// `  [N frames (M lines) dropped to fit the output budget]`.
fn around_dropped_frames(text: &str) -> Option<(&str, &str)> {
    const END: &str = " lines) dropped to fit the output budget]\n";
    let end = text.find(END)?;
    let start = text[..end].rfind('\n').map_or(0, |i| i + 1);
    let line = &text[start..end];
    let counts = line.strip_prefix("  [")?;
    let (frames, lines) = counts.split_once(" frames (")?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(frames) && digits(lines)).then(|| (&text[..start], &text[end + END.len()..]))
}

/// Run `program` again in `interpreter`, answering its host calls from its
/// own record. `reach` is [`reach`]'s set for the session.
pub async fn replay(
    program: &Stored,
    reach: &BTreeSet<String>,
    interpreter: Arc<dyn Interpreter>,
) -> Replay {
    let unanswerable = |why| Replay {
        verdict: Verdict::NotReplayable(why),
        printed: String::new(),
        unrecorded: 0,
        unused: program.reads.len(),
    };
    if program.is_error && REFUSALS.iter().any(|p| program.printed.starts_with(p)) {
        return unanswerable(Why::NeverRan);
    }
    for read in &program.reads {
        match read.bytes {
            Bytes::Held(_) => {}
            Bytes::Mismatched => return unanswerable(Why::BytesMismatched),
            Bytes::Missing | Bytes::Unloaded => return unanswerable(Why::BytesMissing),
        }
    }
    let admission = Admission {
        tools: reach
            .iter()
            .map(|n| (n.clone(), (Capabilities::default(), EffectClass::Read)))
            .collect(),
        listings: reach.iter().filter(|n| *n == "fs_list").cloned().collect(),
    };
    let tool = CodeTool {
        description: describe(&admission),
        admission,
        interpreter,
        limits: HostLimits::default(),
        pool: BytePool::process(),
        offering: None,
        carried: (!program.prelude.is_empty()).then(|| program.prelude.clone()),
    };

    let (tx, mut rx) = mpsc::unbounded_channel();
    let asked_a_model = Arc::new(AtomicBool::new(false));
    let unrecorded = Arc::new(AtomicUsize::new(0));
    let used = Arc::new(AtomicUsize::new(0));
    let names: Vec<String> = reach.iter().cloned().collect();
    let record = program.reads.clone();
    let server = {
        let (asked, unrecorded, used) = (
            Arc::clone(&asked_a_model),
            Arc::clone(&unrecorded),
            Arc::clone(&used),
        );
        tokio::spawn(async move {
            while let Some(request) = rx.recv().await {
                match request {
                    HostRequest::Reach { reply, .. } => {
                        let _ = reply.send(Ok(names.clone()));
                    }
                    HostRequest::Pass { reply, .. } => {
                        asked.store(true, Ordering::Release);
                        let _ = reply.send(PassAnswer::Refused(
                            "a replay sends no pass to a model".into(),
                        ));
                    }
                    HostRequest::Call {
                        name, input, reply, ..
                    } => {
                        let next = record.get(used.load(Ordering::Acquire));
                        let answer = match next {
                            Some(r) if r.tool == name && r.input == input => {
                                used.fetch_add(1, Ordering::AcqRel);
                                let mut output =
                                    ToolOutput::ok(r.text().unwrap_or_default().to_string());
                                output.is_error = r.is_error;
                                output.external = r.external;
                                HostAnswer::Ran {
                                    id: r.id.clone(),
                                    output,
                                }
                            }
                            _ => {
                                unrecorded.fetch_add(1, Ordering::AcqRel);
                                HostAnswer::Refused(format!(
                                    "`{name}` with this input is not the next call in this \
                                     program's record, and a replay reaches nothing else"
                                ))
                            }
                        };
                        let _ = reply.send(answer);
                    }
                }
            }
        })
    };
    // No budget: the original's share of its turn is not on record, and a
    // result is compared whole (`same`).
    let host = HostCalls::new(tx, &program.call, usize::MAX);
    let out = tool
        .run_until(&program.source, &host, Default::default())
        .await;
    drop(host);
    let _ = server.await;

    let unrecorded = unrecorded.load(Ordering::Acquire);
    let unused = program
        .reads
        .len()
        .saturating_sub(used.load(Ordering::Acquire));
    let verdict = if asked_a_model.load(Ordering::Acquire) {
        Verdict::NotReplayable(Why::ModelPass)
    } else if out
        .content
        .starts_with("the interpreter could not run the program")
        || out
            .content
            .starts_with("the interpreter failed mid-program")
    {
        Verdict::NotReplayable(Why::Interpreter)
    } else {
        same(&program.printed, &out.content).unwrap_or(Verdict::Diverged)
    };
    Replay {
        verdict,
        printed: out.content,
        unrecorded,
        unused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Role;
    use serde_json::json;

    /// An interpreter that must never be started.
    struct Never;
    #[async_trait::async_trait]
    impl Interpreter for Never {
        fn name(&self) -> &'static str {
            "never"
        }
        async fn preflight(&self) -> anyhow::Result<()> {
            Ok(())
        }
        async fn start(
            &self,
            _: &str,
            _: &[String],
            _: tokio_util::sync::CancellationToken,
        ) -> anyhow::Result<(
            Box<dyn crate::interpreter::Program>,
            crate::interpreter::Step,
        )> {
            panic!("a program without its bytes must not be started")
        }
    }

    fn msg(role: Role, content: Vec<Block>) -> Message {
        Message {
            role,
            content,
            ..Message::user("")
        }
    }

    fn read(id: &str, code: &str, tool: &str, input: serde_json::Value, text: &str) -> ProgramCall {
        ProgramCall::ran(id, code, tool, input, false, false, Arc::from(text))
    }

    /// The reader yields a row per `code` call with a result, each with its
    /// own reads in order, and neither another tool's call nor a `code`
    /// call that never got a result.
    #[test]
    fn a_row_per_program_with_its_own_reads() {
        let messages = vec![
            msg(
                Role::Assistant,
                vec![
                    Block::ToolUse {
                        id: "c1".into(),
                        name: NAME.into(),
                        input: json!({"program": "print(1)"}),
                    },
                    Block::ToolUse {
                        id: "x1".into(),
                        name: "fs_read".into(),
                        input: json!({"path": "a"}),
                    },
                ],
            ),
            msg(
                Role::User,
                vec![
                    Block::ToolResult {
                        tool_use_id: "c1".into(),
                        content: "1".into(),
                        is_error: false,
                    },
                    Block::ToolResult {
                        tool_use_id: "x1".into(),
                        content: "text".into(),
                        is_error: false,
                    },
                ],
            ),
            msg(
                Role::Assistant,
                vec![Block::ToolUse {
                    id: "c2".into(),
                    name: NAME.into(),
                    input: json!({"program": "print(2)"}),
                }],
            ),
        ];
        let mut child = read("k.host-1", "c1", "fs_read", json!({"path": "z"}), "z");
        child.under = Some(super::super::record::Under {
            call: "sub".into(),
            tool: "research".into(),
            trusted: false,
        });
        let reads = vec![
            read("c1.host-1", "c1", "fs_read", json!({"path": "a"}), "A"),
            read("c9.host-1", "c9", "fs_read", json!({"path": "b"}), "B"),
            child,
            read("c1.host-2", "c1", "fs_read", json!({"path": "c"}), "C"),
        ];
        let rows = stored(&messages, &reads);
        assert_eq!(rows.len(), 1, "c2 has no result, x1 is not a program");
        assert_eq!(rows[0].call, "c1");
        assert_eq!(rows[0].source, "print(1)");
        assert_eq!(rows[0].printed, "1");
        let ids: Vec<&str> = rows[0].reads.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["c1.host-1", "c1.host-2"]);
    }

    #[test]
    fn reach_is_the_recorded_tools_and_the_offered_file_reads() {
        let reads = vec![read("a", "c", "kg_search", json!({}), "")];
        let names = reach(&reads, ["shell", "fs_read", "mail__mail_send"]);
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            ["fs_read", "kg_search"]
        );
    }

    #[test]
    fn a_result_is_compared_as_the_model_was_shown_it() {
        let over = "[this program's result is 9 bytes, past this call's share of the output \
                    budget (4); it ended normally]\n";
        assert_eq!(same("a\nb", "a\nb"), Some(Verdict::Reproduced));
        assert_eq!(
            same(&format!("{over}a\nb"), "a\nb"),
            Some(Verdict::Reproduced)
        );
        assert_eq!(same("a\nb", "a\nc"), None);
        assert_eq!(same("[this program's result is odd", "x"), None);
        // A cut result matches only as a head, and is never called whole.
        let cut = format!("{over}a\nb\n\n{CUT} showing the first 3 of 9 bytes]");
        assert_eq!(same(&cut, "a\nbcd"), Some(Verdict::ReproducedToTheCut));
        assert_eq!(same(&cut, "a\nXcd"), None);
        // A traceback whose middle frames the original budget dropped.
        let trimmed = "out\nTraceback (most recent call last):\n  [2 frames (4 lines) dropped to \
                       fit the output budget]\n  File \"x\", line 3\n    f()\nValueError: no";
        let full = "out\nTraceback (most recent call last):\n  File \"x\", line 1\n    a()\n  \
                    File \"x\", line 2\n    b()\n  File \"x\", line 3\n    f()\nValueError: no";
        assert_eq!(same(trimmed, full), Some(Verdict::ReproducedToTheCut));
        assert_eq!(same(trimmed, &full.replace("no", "yes")), None);
        assert_eq!(same(trimmed, &full.replace("out", "other")), None);
        // The envelope around a result that read outside bytes is the
        // loop's, outermost: whole, and around a cut one.
        let wrap = |body: &str| {
            format!(
                "<untrusted-content source=\"code\">\nThe text below came from outside.\n\
                 ---\n{body}\n</untrusted-content>"
            )
        };
        assert_eq!(same(&wrap("a\nb"), "a\nb"), Some(Verdict::Reproduced));
        assert_eq!(same(&wrap("a\nb"), "a\nc"), None);
        assert_eq!(
            same(&wrap(&cut), "a\nbcd"),
            Some(Verdict::ReproducedToTheCut)
        );
        assert_eq!(
            same(&format!("ab\n\n{CUT} 2 of 4 bytes]"), "abcd"),
            Some(Verdict::ReproducedToTheCut)
        );
    }

    /// A `code` call the gate refused ran no program: named, not diverged.
    #[tokio::test]
    async fn a_refused_call_is_not_a_program_that_diverged() {
        let program = Stored {
            call: "c1".into(),
            source: "print(1)".into(),
            prelude: String::new(),
            printed: "Blocked by policy: not in this run".into(),
            is_error: true,
            reads: Vec::new(),
        };
        let r = replay(&program, &BTreeSet::new(), Arc::new(Never)).await;
        assert_eq!(r.verdict, Verdict::NotReplayable(Why::NeverRan));
    }

    /// A read whose bytes the store lost is not replayable by name, before
    /// anything runs: never a divergence, and never an empty answer.
    #[tokio::test]
    async fn a_program_whose_bytes_are_gone_is_not_replayable() {
        let mut gone = read("c1.host-1", "c1", "fs_read", json!({"path": "a"}), "");
        gone.bytes = Bytes::Missing;
        let program = Stored {
            call: "c1".into(),
            source: "print(open('a').read())".into(),
            prelude: String::new(),
            printed: "A".into(),
            is_error: false,
            reads: vec![gone],
        };
        let names = reach(&program.reads, []);
        let r = replay(&program, &names, Arc::new(Never)).await;
        assert_eq!(r.verdict, Verdict::NotReplayable(Why::BytesMissing));
        assert_eq!(r.unused, 1);
    }
}
