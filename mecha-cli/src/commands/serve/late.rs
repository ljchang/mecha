//! A deferred call's result, arriving after the run that made it: what both
//! chat hosts do with it (`docs/BACKGROUND-JOBS-DESIGN.md` §2.3; ARCHITECTURE
//! §Background jobs). The queue and the finishing rule are core's
//! (`mecha_core::jobs`); this is the host's half — where the result lands,
//! what is recorded, and what the next run is owed.

use std::collections::HashMap;
use std::path::Path;

use mecha_core::agent::Conversation;
use mecha_core::jobs::Delivered;
use mecha_core::session::{Record, Session, Transcript};

/// What the queue tells its host, in the order it happened: a finished job,
/// or a conversation whose line changed. One channel, so a page sees a
/// picture land before the line that no longer holds it.
pub(super) enum Late {
    Delivered(Box<Delivered>),
    Changed(String),
}

/// A host's job queue and the hand-off from it: every conversation's jobs,
/// one in flight per key (`JobQueue`), and the finished ones waiting for the
/// host's delivery task, which the first turn starts (`start`).
pub(super) struct Jobs {
    pub(super) queue: std::sync::Arc<mecha_core::jobs::JobQueue>,
    delivered: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Late>>>,
    started: std::sync::Once,
    /// Run numbers, unique across the process: a chat removed from the map
    /// and opened again gets a fresh `LateState`, and its numbers must never
    /// meet an earlier incarnation's job (review of #583).
    next_run: std::sync::atomic::AtomicUsize,
}

impl Default for Jobs {
    fn default() -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let changed = tx.clone();
        let queue = mecha_core::jobs::JobQueue::new(move |d| {
            let _ = tx.send(Late::Delivered(Box::new(d)));
        });
        queue.set_watch(move |key| {
            let _ = changed.send(Late::Changed(key.to_string()));
        });
        Jobs {
            queue,
            delivered: std::sync::Mutex::new(Some(rx)),
            started: std::sync::Once::new(),
            next_run: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl Jobs {
    /// The serving host's queue, saying how many jobs it runs where
    /// `mecha system probe jobs.live` reads it (`JobQueue::set_marker`). A
    /// test's queue is `default()`, and writes nothing.
    pub(super) fn marked(name: &str) -> anyhow::Result<Self> {
        let jobs = Jobs::default();
        jobs.queue.set_marker(
            &mecha_core::jobs::marker_dir_under(&mecha_core::work::mecha_home()?),
            name,
        );
        Ok(jobs)
    }

    /// Number the run about to start, for its sink and its `LateState`.
    pub(super) fn number(&self) -> usize {
        self.next_run
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// Hand the finished jobs to `deliver`, once: the first call takes the
    /// receiver, every later one does nothing.
    pub(super) fn start(&self, deliver: impl FnOnce(tokio::sync::mpsc::UnboundedReceiver<Late>)) {
        self.started.call_once(|| {
            if let Some(rx) = self.delivered.lock().ok().and_then(|mut r| r.take()) {
                deliver(rx);
            }
        });
    }
}

/// One conversation's late results, held beside it in the host's map.
#[derive(Default)]
pub(super) struct LateState {
    /// Results that arrived while a run held the conversation, landed when
    /// it hands the conversation back, before its end event sends the page
    /// to re-read.
    pub(super) held: Vec<Delivered>,
    /// Notes owed to the next run — a late result's "it has arrived" —
    /// recorded as `Record::PendingNote` and taken by the next turn.
    notes: Vec<String>,
    /// How many runs the transcript holds an outcome for: the ordinal the
    /// next run's outcome takes.
    runs_recorded: usize,
    /// How each of this conversation's runs ended, by its number
    /// (`Jobs::number`, which its jobs carry): what a late result may do.
    ended: HashMap<usize, RunEnd>,
}

impl LateState {
    /// As a resumed transcript leaves it: the notes no run has taken, and
    /// the outcomes already written.
    pub(super) fn resumed(t: &Transcript) -> Self {
        LateState {
            notes: t.pending_notes.clone(),
            runs_recorded: t.outcomes.len(),
            ..Default::default()
        }
    }

    /// As the transcript at `path` leaves it; a file that will not read
    /// owes nothing, which only costs a note.
    pub(super) fn of_file(path: &Path) -> Self {
        Session::read(path)
            .map(|t| Self::resumed(&t))
            .unwrap_or_default()
    }

    /// Run `run` handed back: `ok` or rolled back, and whether it `wrote`
    /// its outcome.
    pub(super) fn ended(&mut self, run: usize, ok: bool, wrote: bool) {
        let end = match (ok, wrote) {
            (false, _) => RunEnd::RolledBack,
            (true, false) => RunEnd::Unwritten,
            (true, true) => {
                self.runs_recorded += 1;
                RunEnd::Wrote(self.runs_recorded - 1)
            }
        };
        self.ended.insert(run, end);
    }

    /// The notes owed to the run about to start.
    pub(super) fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// Put back notes a run took and did not deliver: it ended in error and
    /// was rolled back, and the file still owes them (`Record::PendingNote`
    /// retires only at an outcome), so memory owes them too.
    pub(super) fn owe(&mut self, notes: Vec<String>) {
        let mut notes = notes;
        notes.append(&mut self.notes);
        self.notes = notes;
    }

    /// Forget how every run ended, as a reopened chat would.
    #[cfg(test)]
    pub(super) fn forget_outcomes(&mut self) {
        self.ended.clear();
    }
}

/// How a run handed its conversation back, for its jobs' late results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunEnd {
    /// It wrote its outcome, this ordinal among the file's: a late failure
    /// books against it.
    Wrote(usize),
    /// It ended `Ok` but its outcome did not write: its call is still in the
    /// conversation, so its picture still lands, and only the booking has
    /// nowhere to go (review of #583).
    Unwritten,
    /// It ended in error and was rolled back, call and all: its job's late
    /// result has no message to land in, no run and no note (review of #573,
    /// pass 9).
    RolledBack,
}

/// What the next run is told when a late result has arrived since the last
/// reply: the call and what its result now reads, facts only (§5.2) — what
/// to do about it is the tool description's. Capped, since it rides every
/// request of that run. A result from outside is never quoted here: notes
/// arm taint by stem only, and a cut would land inside its envelope, so the
/// note points at the result instead (review of #583).
fn arrived_note(tool: &str, content: &str, external: bool) -> String {
    const MAX: usize = 800;
    if external {
        return format!(
            "The {tool} call from an earlier turn has finished since your last reply. Its result \
             came from outside this machine; it is in the conversation, as data."
        );
    }
    let mut said = content.trim();
    if said.len() > MAX {
        let mut at = MAX;
        while !said.is_char_boundary(at) {
            at -= 1;
        }
        said = &said[..at];
    }
    format!(
        "The {tool} call from an earlier turn has finished since your last reply. Its result now \
         reads:\n{said}"
    )
}

/// A late result into a conversation in hand (§2.3): settled by the loop's
/// own rule (cap, envelope, taint armed from what came back), put where its
/// "being made" result is and recorded there, the taint recorded whether or
/// not a result was left to rewrite — a compaction may have cut it, and
/// what came back still entered — a failure booked against the run that
/// made the call, and a note owed to the next run.
pub(super) fn land(
    state: &mut LateState,
    session: &Session,
    convo: &mut Conversation,
    late: &Delivered,
) {
    let end = state.ended.get(&late.run).copied();
    // What came back entered whatever happened to the call, so its taint is
    // armed and recorded on every path below.
    let out = late.settle(&mut convo.taint);
    let run = match end {
        Some(RunEnd::Wrote(ordinal)) => Some(ordinal),
        Some(RunEnd::Unwritten) => None,
        // Rolled back, call and all: no result to rewrite, no run to book a
        // failure against, no picture the model knows it asked for. And a
        // run this conversation never saw — an earlier incarnation's, which
        // its removal should have stopped (`release_*` refuse while a job is
        // out) — is no answer to anything here either: whatever settled that
        // call on reopening stands.
        Some(RunEnd::RolledBack) | None => {
            let _ = session.append(&Record::Taint(convo.taint));
            return;
        }
    };
    if let Some(index) = convo.apply_late(&late.call_id, &out.content, out.is_error, out.external) {
        if let Err(e) = session.append(&Record::LateResult {
            index,
            tool_use_id: late.call_id.clone(),
            content: out.content.clone(),
            is_error: out.is_error,
            external: out.external,
        }) {
            tracing::warn!("a late result was not recorded: {e:#}");
        }
    }
    if let Err(e) = session.append(&Record::Taint(convo.taint)) {
        tracing::warn!("a late result's taint was not recorded: {e:#}");
    }
    if let (true, Some(run)) = (out.is_error, run) {
        let _ = session.append(&Record::LateFailure {
            run,
            tool_use_id: late.call_id.clone(),
        });
    }
    let note = arrived_note(&late.tool, &out.content, out.external);
    if let Err(e) = session.append(&Record::PendingNote { note: note.clone() }) {
        tracing::warn!("a late result's note was not recorded: {e:#}");
    }
    state.notes.push(note);
}

/// A decided browse's answer, or the owner's no, into the conversation that
/// proposed it: in place of the proposing call's own result, by the loop's
/// rule for `browse` ([`Delivered::settle`]), so page text is wrapped as data
/// and arms `untrusted` before any later call is judged. The call's run ended
/// long ago, so there is no run to book a failure against.
///
/// The conversation holds private data already (that is why the browse was
/// proposed), so an answer from outside arms the whole interlock here, as it
/// must.
pub(super) fn land_browse(
    state: &mut LateState,
    session: &Session,
    convo: &mut Conversation,
    late: &Delivered,
) {
    let out = late.settle(&mut convo.taint);
    // The taint first: a crash after it leaves a chat too careful, never one
    // that holds a page and reads as clean.
    if let Err(e) = session.append(&Record::Taint(convo.taint)) {
        tracing::warn!("a browse's taint was not recorded: {e:#}");
    }
    let note = match convo.apply_late(&late.call_id, &out.content, out.is_error, out.external) {
        Some(index) => {
            if let Err(e) = session.append(&Record::LateResult {
                index,
                tool_use_id: late.call_id.clone(),
                content: out.content.clone(),
                is_error: out.is_error,
                external: out.external,
            }) {
                tracing::warn!("a browse's answer was not recorded: {e:#}");
            }
            // And again after it: a replayed `LateResult` drops the
            // checkpoints written before it from the taint timeline, so the
            // one above leaves the answer itself of unknown provenance.
            if let Err(e) = session.append(&Record::Taint(convo.taint)) {
                tracing::warn!("a browse's taint was not recorded: {e:#}");
            }
            arrived_note(&late.tool, &out.content, out.external)
        }
        // The call was compacted away or rolled back. The answer is still in
        // the owner's store, and saying so beats a silence.
        None => format!(
            "A browse this conversation proposed earlier has been decided, but the {} call is no \
             longer in it. The user can read what came of it with `mecha browses list --all`.",
            late.tool
        ),
    };
    if let Err(e) = session.append(&Record::PendingNote { note: note.clone() }) {
        tracing::warn!("a browse's note was not recorded: {e:#}");
    }
    state.notes.push(note);
}

/// Whether a `being made:` result of `name`'s may be an orphan the restart
/// repair settles: a picture always (#583's guarantee, which holds whatever
/// the image feature reads now), a tool that defers, and a tool this
/// registry no longer holds — a skipped MCP server, a feature switched off —
/// since a restart is exactly what removes one, and an orphan it leaves would
/// sit "being made" for good, a dead Stop on the page (review of #666). Only
/// a tool still registered and known not to defer keeps its words.
pub(super) fn may_be_orphan(registry: &mecha_core::tool::Registry, name: &str) -> bool {
    name == "image_generate" || registry.get(name).is_none_or(|t| t.defers())
}

/// The names of the tools in `registry` whose calls defer (`Tool::defers`),
/// for the page's still-out rows (§8).
pub(super) fn deferring(
    registry: &mecha_core::tool::Registry,
) -> std::collections::HashSet<String> {
    registry
        .iter()
        .filter(|t| t.defers())
        .map(|t| t.name().to_string())
        .collect()
}

/// What a deferring tool's orphaned result reads once the server that held
/// its job has restarted (§8): the harness's words, since nothing it can
/// check says whether the work finished.
pub(super) const RESTARTED: &str = "not made: the server restarted";

/// Settle every "being made" result a resumed conversation holds, when no
/// job can be behind it (§2.3, the restart repair): by what the workspace
/// holds, never by the absent job (`imagegen::repair_orphan`). Recorded as
/// late results, then one taint checkpoint covering them. A call is an
/// orphan only if its tool defers (`defers`, the registry's
/// `Tool::defers`): `image_generate` is settled from its manifest, and any
/// other deferring tool — an MCP server's background tool (§8) — has no
/// artifact the harness can vouch for, so it reads the harness's own
/// `not made: the server restarted`. Every repair is the harness's words,
/// recorded not external (§2.3's rule for that branch). No failure is
/// booked: the run that made the call is not known from here.
pub(super) fn repair_orphans(
    session: &Session,
    workspace: &Path,
    convo: &mut Conversation,
    defers: &dyn Fn(&str) -> bool,
) {
    use mecha_core::message::Block;
    // The calls that could have deferred: an orphan is identified by its
    // call, never by its words, which any tool's result can carry — a shell
    // echo, a file read (review of #583, pass 6).
    let renders: std::collections::HashMap<&str, &str> = convo
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::ToolUse { id, name, .. } if defers(name) => Some((id.as_str(), name.as_str())),
            _ => None,
        })
        .collect();
    let orphans: Vec<(String, String, String)> = convo
        .messages
        .iter()
        .filter(|m| m.role == mecha_core::message::Role::User)
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::ToolResult {
                tool_use_id,
                content,
                ..
            } if content.starts_with(mecha_core::imagegen::BEING_MADE) => renders
                .get(tool_use_id.as_str())
                .map(|name| (tool_use_id.clone(), name.to_string(), content.clone())),
            _ => None,
        })
        .collect();
    if orphans.is_empty() {
        return;
    }
    for (id, name, content) in orphans {
        let repaired = if name == "image_generate" {
            mecha_core::imagegen::repair_orphan(workspace, &id, &content)
        } else {
            Some((RESTARTED.to_string(), true))
        };
        let Some((settled, is_error)) = repaired else {
            continue;
        };
        if let Some(index) = convo.apply_late(&id, &settled, is_error, false) {
            if let Err(e) = session.append(&Record::LateResult {
                index,
                tool_use_id: id,
                content: settled,
                is_error,
                external: false,
            }) {
                tracing::warn!("a repaired late result was not recorded: {e:#}");
            }
        }
    }
    let _ = session.append(&Record::Taint(convo.taint));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation_with(tool: &str, id: &str, result: &str) -> Conversation {
        use mecha_core::message::{Block, Message};
        let mut convo = Conversation::user("go");
        convo.messages.push(Message::assistant(vec![Block::ToolUse {
            id: id.into(),
            name: tool.into(),
            input: serde_json::json!({}),
        }]));
        convo
            .messages
            .push(Message::tool_results(vec![Block::ToolResult {
                tool_use_id: id.into(),
                content: result.into(),
                is_error: false,
            }]));
        convo
    }

    fn scratch_session(name: &str) -> (Session, mecha_core::testdir::TestDir) {
        let dir = mecha_core::testdir::TestDir::new(&format!("late-{name}"));
        let session = Session::create(
            &dir,
            mecha_core::session::SessionMeta {
                id: format!("20261012T000000-{name}"),
                created_at: chrono::Utc::now(),
                provider: "scripted".into(),
                model: "m".into(),
                workspace: dir.to_path_buf(),
                title: None,
                kind: None,
            },
        )
        .unwrap();
        (session, dir)
    }

    fn result_of(convo: &Conversation, id: &str) -> (String, bool) {
        convo
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .find_map(|b| match b {
                mecha_core::message::Block::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } if tool_use_id == id => Some((content.clone(), *is_error)),
                _ => None,
            })
            .unwrap()
    }

    /// A deferring tool that is not the picture — an MCP server's background
    /// tool (§8) — has nothing the harness can check after a restart, so its
    /// orphan reads the harness's own words, recorded not external. Keyed on
    /// the call: the same words from a tool that does not defer stay.
    /// A restart can remove the very tool whose job it lost: a registry
    /// without it still lets its orphan be settled, and a picture is settled
    /// whatever the registry holds (review of #666).
    #[test]
    fn a_tool_the_registry_no_longer_holds_may_still_leave_an_orphan() {
        let empty = mecha_core::tool::Registry::new();
        assert!(may_be_orphan(&empty, "video_generate"));
        assert!(may_be_orphan(&empty, "image_generate"));
        let mut registry = mecha_core::tool::Registry::new();
        registry.insert(std::sync::Arc::new(Plain));
        assert!(
            !may_be_orphan(&registry, "plain"),
            "registered, does not defer"
        );
    }

    struct Plain;

    #[async_trait::async_trait]
    impl mecha_core::tool::Tool for Plain {
        fn name(&self) -> &str {
            "plain"
        }
        fn description(&self) -> &str {
            "a tool that answers at once"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        async fn call(
            &self,
            _input: serde_json::Value,
            _ctx: &mecha_core::tool::ToolCtx,
        ) -> anyhow::Result<mecha_core::tool::ToolOutput> {
            Ok(mecha_core::tool::ToolOutput::ok("done"))
        }
    }

    #[test]
    fn a_deferring_tools_orphan_is_settled_and_another_tools_words_are_not() {
        let (session, dir) = scratch_session("orphan");
        let made = format!("{}`render` is running.", mecha_core::imagegen::BEING_MADE);
        let mut convo = conversation_with("render", "r1", &made);
        let defers = |name: &str| name == "render";
        repair_orphans(&session, &dir, &mut convo, &defers);
        assert_eq!(result_of(&convo, "r1"), (RESTARTED.to_string(), true));
        let file = std::fs::read_to_string(&session.path).unwrap();
        assert!(file.contains(r#""record":"late_result""#), "{file}");
        assert!(
            file.contains(r#""external":false"#),
            "the harness's words: {file}"
        );

        let (session, dir) = scratch_session("echo");
        let mut convo = conversation_with("shell", "s1", &made);
        repair_orphans(&session, &dir, &mut convo, &defers);
        assert_eq!(result_of(&convo, "s1"), (made.clone(), false));
    }

    /// Recall reads a chat a late delivery wrote into as that delivery
    /// leaves it: a picture made on this machine, finished or failed, leaves
    /// a clean chat clean, and a result from outside marks it. Written by
    /// `land` itself, so a record the door comes to write after its
    /// checkpoint, which recall's reader does not name, fails here rather
    /// than quietly closing every chat that made a picture (as the note did:
    /// 195 passages in nine chats, before #891).
    #[test]
    fn a_late_delivery_leaves_a_chat_as_recall_reads_it() {
        use mecha_core::tool::spans::held_outside_content;
        let made = format!(
            "{}`image_generate` is running.",
            mecha_core::imagegen::BEING_MADE
        );
        for (external, failed) in [(false, false), (false, true), (true, false)] {
            let (session, _dir) = scratch_session(&format!("recall-{external}-{failed}"));
            // The turn as a run leaves it: its messages, then its checkpoint.
            let mut convo = conversation_with("image_generate", "c1", &made);
            for message in &convo.messages {
                session.append(&Record::Message(message.clone())).unwrap();
            }
            session.append(&Record::Taint(convo.taint)).unwrap();
            let before = std::fs::read_to_string(&session.path).unwrap();
            assert!(!held_outside_content(&before), "{before}");

            let mut state = LateState::default();
            state.ended(0, true, true);
            let output = if failed {
                mecha_core::tool::ToolOutput::err("Image generation failed: the server went away.")
            } else {
                mecha_core::tool::ToolOutput::ok("images/a.png")
            };
            let output = if external {
                output.from_outside()
            } else {
                output
            };
            land(
                &mut state,
                &session,
                &mut convo,
                &Delivered {
                    key: "k".into(),
                    call_id: "c1".into(),
                    tool: "image_generate".into(),
                    output,
                    terms: mecha_core::jobs::Terms {
                        cap: 16 * 1024,
                        ..Default::default()
                    },
                    run: 0,
                },
            );
            let after = std::fs::read_to_string(&session.path).unwrap();
            // Every record the door writes after its checkpoint was written.
            assert!(after.contains(r#""record":"pending_note""#), "{after}");
            assert_eq!(
                after.contains(r#""record":"late_failure""#),
                failed,
                "{after}"
            );
            assert_eq!(
                held_outside_content(&after),
                external,
                "external {external}, failed {failed}: {after}"
            );
        }
    }

    /// A failed run's notes are owed again, ahead of any that arrived while
    /// it ran.
    #[test]
    fn a_failed_runs_notes_are_owed_again_first() {
        let mut state = LateState::default();
        state.notes.push("older".into());
        let taken = state.take_notes();
        state.notes.push("newer".into());
        state.owe(taken);
        assert_eq!(
            state.take_notes(),
            vec!["older".to_string(), "newer".to_string()]
        );
    }
}
