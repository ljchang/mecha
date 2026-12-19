//! What happened to a top-level call, kept outside the message history.
//! Inputs and raw results can contain private data the transcript never
//! received (especially beyond the cap). Keep only byte counts and digests,
//! never a preview, error string, spill path or second copy of the payload.

use crate::document::sha256_hex;
use crate::message::ToolSpec;
use crate::tool::{effect::EffectClass, ToolFailureKind, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The session vocabulary is independent of the detector's payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatRung {
    Change,
    Delegate,
    Guessing,
    Rewording,
    #[serde(other)]
    Other,
}

impl RepeatRung {
    fn from_crossing(rung: crate::boredom::Rung) -> (Self, Option<usize>) {
        use crate::boredom::Rung;
        match rung {
            Rung::Change => (Self::Change, None),
            Rung::Delegate => (Self::Delegate, None),
            Rung::Guessing { arguments } => (Self::Guessing, Some(arguments)),
            Rung::Rewording { arguments } => (Self::Rewording, Some(arguments)),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Ran,
    Staged,
    Denied,
    Blocked,
    MalformedInput,
    UnknownTool,
    StagingFailed,
    /// The tool ran and reported that its server was never asked
    /// (`ToolOutput::not_dispatched`).
    NotDispatched,
    /// The model asked for it and the loop never reached it: a closing
    /// turn dropped the call, or the run ended first. Nothing ran.
    Discarded,
    /// Handed to the host's queue; its result arrives after this run.
    Pending,
    /// No result came back in time. It may or may not have run.
    Unsettled,
    #[serde(other)]
    Unknown,
}

/// The guard that refused a call. A send keeps its original guard when
/// escalation ends in a machine refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedBy {
    Interlock,
    LeakGuard,
    /// A forbid rule preempted an already required send escalation.
    EscalatedForbid,
    Policy,
    ArgumentGuard,
    AccessEscalation,
    Hook,
    PhaseGate,
    Restriction,
    TaskBatch,
    SandboxChanged,
    PictureAlreadyStarted,
    QueueBusy,
    StoppedWhileWaiting,
    ToolFlag,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Call {
    pub version: u32,
    /// Writer capability, independent of whether detection was enabled.
    /// A run with no crossings otherwise looks like an older writer's.
    #[serde(default)]
    pub repeat_records: bool,
    pub run_id: String,
    pub batch: usize,
    pub ordinal: usize,
    pub tool_use_id: String,
    pub name: String,
    pub harness: bool,
    pub schema_hash: Option<String>,
    pub effect: EffectClass,
    pub disposition: Disposition,
    /// Absent on earlier version-1 rows, even for blocked calls.
    #[serde(default)]
    pub blocked_by: Option<BlockedBy>,
    pub is_error: bool,
    #[serde(default, deserialize_with = "failure_kind")]
    pub failure_kind: Option<ToolFailureKind>,
    pub not_dispatched: bool,
    pub input_sha256: String,
    pub input_bytes: usize,
    pub output_sha256: Option<String>,
    pub output_bytes: Option<usize>,
    pub completion_order: usize,
}

fn failure_kind<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ToolFailureKind>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

impl Call {
    pub(crate) fn settle(
        &mut self,
        order: usize,
        disposition: Disposition,
        blocked_by: Option<BlockedBy>,
        content: &str,
        is_error: bool,
    ) {
        debug_assert_eq!(
            matches!(disposition, Disposition::Blocked),
            blocked_by.is_some()
        );
        self.completion_order = order;
        self.disposition = disposition;
        self.blocked_by = blocked_by;
        self.is_error = is_error;
        self.output_bytes = Some(content.len());
        self.output_sha256 = Some(sha256_hex(content.as_bytes()));
    }

    pub(crate) fn blocked(&mut self, order: usize, guard: BlockedBy, content: &str) {
        self.settle(order, Disposition::Blocked, Some(guard), content, true);
    }

    pub(crate) fn pending(&mut self, order: usize) {
        self.completion_order = order;
        self.disposition = Disposition::Pending;
        self.blocked_by = None;
        self.is_error = false;
    }

    pub(crate) fn unsettled(&mut self) {
        self.disposition = Disposition::Unsettled;
        self.blocked_by = None;
        self.is_error = true;
    }

    pub(crate) fn executed(&mut self, order: usize, out: &ToolOutput) {
        // A queued job's notice passes through here too. It is not the
        // call's result.
        if matches!(self.disposition, Disposition::Pending) {
            return;
        }
        let disposition = if out.refusal {
            Disposition::Blocked
        } else if out.not_dispatched {
            Disposition::NotDispatched
        } else {
            Disposition::Ran
        };
        self.settle(
            order,
            disposition,
            out.refusal.then_some(BlockedBy::ToolFlag),
            &out.content,
            out.is_error,
        );
        self.failure_kind = out.failure_kind;
        self.not_dispatched = out.not_dispatched;
    }
}

/// One run, even when rollback leaves no messages or outcome. The writer
/// binds the enclosing session (some hosts only create it after dispatch).
#[derive(Debug, Clone, Default)]
pub(crate) struct RunCalls {
    id: Option<String>,
    batches: usize,
    rows: Vec<Option<Call>>,
    repeats: Vec<(usize, crate::boredom::Rung, String)>,
}

impl RunCalls {
    pub(crate) fn issue<'a>(
        &mut self,
        calls: impl IntoIterator<Item = (&'a str, &'a str, &'a Value)>,
        harness: bool,
        specs: &[ToolSpec],
        effect: impl Fn(&str) -> EffectClass,
    ) -> &mut [Option<Call>] {
        let start = self.rows.len();
        for (ordinal, (id, name, input)) in calls.into_iter().enumerate() {
            let bytes = crate::compact::canonical(input).to_string();
            let spec = specs.iter().find(|s| s.name == name);
            self.rows.push(Some(Call {
                version: 1,
                repeat_records: true,
                run_id: self
                    .id
                    .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
                    .clone(),
                batch: self.batches,
                ordinal,
                tool_use_id: id.to_owned(),
                name: name.to_owned(),
                harness,
                schema_hash: spec.map(|s| crate::surface::fingerprint(std::slice::from_ref(s))),
                effect: effect(name),
                input_bytes: bytes.len(),
                input_sha256: sha256_hex(bytes.as_bytes()),
                // A closing turn can discard tool uses without producing
                // any output. An absent result differs from an empty one.
                disposition: Disposition::Discarded,
                blocked_by: None,
                is_error: true,
                failure_kind: None,
                not_dispatched: false,
                output_sha256: None,
                output_bytes: None,
                completion_order: ordinal,
            }));
        }
        if self.rows.len() > start {
            self.batches += 1;
        }
        &mut self.rows[start..]
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Call> {
        self.rows.iter().flatten()
    }

    /// The loop observes the model batch before issuing any harness checks.
    pub(crate) fn repeat(&mut self, rung: crate::boredom::Rung, tool: &str) {
        self.repeats
            .push((self.batches.saturating_sub(1), rung, tool.to_owned()));
    }

    #[cfg(feature = "memory-prototype")]
    pub(crate) fn crossing(&self, batch: usize) -> Option<(RepeatRung, &str)> {
        let (at, rung, tool) = self.repeats.last()?;
        (*at == batch).then(|| (RepeatRung::from_crossing(*rung).0, tool.as_str()))
    }

    pub(super) fn repeats<'a>(
        &'a self,
        session_id: &'a str,
    ) -> impl Iterator<Item = super::Record> + 'a {
        // A crossing is observed after a batch, so the run has its id. One
        // without is dropped: a diagnostic row never fails the writer.
        let id = self.id.as_ref();
        self.repeats.iter().filter_map(move |(batch, rung, tool)| {
            let (rung, targets) = RepeatRung::from_crossing(*rung);
            Some(super::Record::Repeat {
                session_id: session_id.to_owned(),
                run_id: id?.clone(),
                batch: *batch,
                rung,
                targets,
                tool: tool.clone(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Disposition;
    use crate::agent::Conversation;
    use crate::session::{record_run_messages_and_metadata, Record};
    use crate::tool::effect::EffectClass;

    #[test]
    fn only_shape_crossings_carry_target_counts() {
        use crate::boredom::Rung;
        let mut calls = super::RunCalls::default();
        for (batch, (rung, word, count)) in [
            (Rung::Change, "change", None),
            (Rung::Guessing { arguments: 4 }, "guessing", Some(4)),
            (Rung::Rewording { arguments: 5 }, "rewording", Some(5)),
            (Rung::Delegate, "delegate", None),
        ]
        .into_iter()
        .enumerate()
        {
            calls.issue([("id", "read", &serde_json::json!({}))], false, &[], |_| {
                EffectClass::Read
            });
            calls.repeat(rung, "read");
            let value = serde_json::to_value(calls.repeats("s").last().unwrap()).unwrap();
            assert_eq!(value["session_id"], "s");
            assert_eq!(value["batch"], batch);
            assert_eq!(value["rung"], word);
            assert_eq!(value["targets"], serde_json::json!(count));
        }
    }

    #[test]
    fn failed_call_record_does_not_abort_the_remaining_writes() {
        let mut convo = Conversation::user("test");
        let input = serde_json::json!({});
        convo.calls.issue(
            [("a", "one", &input), ("b", "two", &input)],
            false,
            &[],
            |_| EffectClass::Undeclared,
        );
        let mut written = Vec::new();
        record_run_messages_and_metadata(
            &mut written,
            "session",
            &[],
            &convo,
            |written, record| {
                if matches!(record, Record::Call { call, .. } if call.ordinal == 0) {
                    anyhow::bail!("simulated write error");
                }
                written.push(record.clone());
                Ok(())
            },
            |_, _| Ok(false),
        )
        .unwrap();
        assert!(matches!(written.as_slice(), [
            Record::Message(_), Record::Call {call,..}, Record::Grants {..}, Record::GoalAnchor {..}
        ] if call.ordinal == 1));
    }

    /// A queued job's notice reaches `executed` after the row is marked
    /// pending, and a timed-out call never reaches it. Neither may read
    /// as a call that ran, and neither may vanish from the record.
    #[test]
    fn a_queued_call_stays_pending_and_a_timed_out_one_is_unsettled() {
        let mut convo = Conversation::user("test");
        let input = serde_json::json!({});
        let rows = convo.calls.issue(
            [("a", "one", &input), ("b", "two", &input)],
            false,
            &[],
            |_| EffectClass::Undeclared,
        );
        rows[0].as_mut().unwrap().pending(0);
        rows[0]
            .as_mut()
            .unwrap()
            .executed(1, &crate::tool::ToolOutput::ok("queued"));
        rows[1].as_mut().unwrap().unsettled();
        let rows: Vec<_> = convo.calls.iter().collect();
        assert_eq!(rows.len(), 2);
        assert!(matches!(rows[0].disposition, Disposition::Pending));
        assert!(rows[0].output_sha256.is_none() && !rows[0].is_error);
        assert!(matches!(rows[1].disposition, Disposition::Unsettled));
        assert!(rows[1].output_sha256.is_none() && rows[1].is_error);
    }

    /// Two things used to share one word (review of #1103): a call the
    /// loop never reached, and a tool that ran and said its server was
    /// never asked. A reader counting sends needs them apart.
    #[test]
    fn a_call_the_loop_never_reached_is_not_one_the_tool_reported_unsent() {
        let mut convo = Conversation::user("test");
        let input = serde_json::json!({});
        let rows = convo.calls.issue(
            [("a", "one", &input), ("b", "two", &input)],
            true,
            &[],
            |_| EffectClass::Undeclared,
        );
        let mut unsent = crate::tool::ToolOutput::ok("not sent");
        unsent.is_error = true;
        unsent.not_dispatched = true;
        rows[1].as_mut().unwrap().executed(0, &unsent);
        let rows: Vec<_> = convo.calls.iter().collect();
        assert!(matches!(rows[0].disposition, Disposition::Discarded));
        assert!(rows[0].output_sha256.is_none());
        assert!(matches!(rows[1].disposition, Disposition::NotDispatched));
        assert!(rows[1].not_dispatched && rows[1].output_sha256.is_some());
        // The harness's own calls are marked, so a reader can leave them out.
        assert!(rows.iter().all(|r| r.harness));
    }

    /// `deserialize_with` alone makes the key required. A row written
    /// without it, or with a kind this build does not know, still loads.
    #[test]
    fn a_row_without_a_failure_kind_or_with_an_unknown_one_loads() {
        let mut convo = Conversation::user("test");
        let input = serde_json::json!({});
        convo.calls.issue([("a", "one", &input)], false, &[], |_| {
            EffectClass::Undeclared
        });
        let mut row = serde_json::to_value(convo.calls.iter().next().unwrap()).unwrap();
        row.as_object_mut().unwrap().remove("failure_kind");
        let loaded: super::Call = serde_json::from_value(row.clone()).unwrap();
        assert!(loaded.failure_kind.is_none());
        row["failure_kind"] = serde_json::json!("a_kind_from_the_future");
        row["disposition"] = serde_json::json!("a_disposition_from_the_future");
        let loaded: super::Call = serde_json::from_value(row).unwrap();
        assert!(loaded.failure_kind.is_none());
        assert!(matches!(loaded.disposition, Disposition::Unknown));
    }
}
