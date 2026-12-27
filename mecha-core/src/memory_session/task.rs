//! The one-shot protocol on an append-only board transcript.
use super::{
    authority::{self, Frozen},
    *,
};
use crate::{
    memory::RevisionRef,
    memory_experience_bridge::open_nofollow,
    questions::{Question, QuestionKind},
};
use std::os::unix::fs::MetadataExt;

/// The host freezes the entire opening, including the position of the one
/// block an owner answer came from. No inference from stems in the transcript.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskOpening {
    pub(super) blocks: Vec<String>,
    pub(super) answer: Option<String>,
    pub(super) plan: bool,
    // Older frozen ranges include this field. Their original bytes remain sealed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) delivery_seed: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) recalled: Vec<String>,
}

impl TaskOpening {
    pub fn seed(seed: &str, note: Option<&str>) -> Self {
        Self {
            blocks: std::iter::once(seed)
                .chain(note)
                .map(String::from)
                .collect(),
            answer: None,
            plan: false,
            delivery_seed: None,
            recalled: Vec::new(),
        }
    }

    /// Kept separate from the seed and from every owner answer position.
    pub fn with_recall(mut self, recalled: &[String]) -> Self {
        self.recalled = recalled.to_vec();
        self
    }

    /// Only for the host's owner-authenticated answer path.
    pub fn owner_answer(question: &Question, answer: &str) -> Self {
        Self::owner_answer_with_context(question, answer, "")
    }

    pub fn owner_answer_with_context(question: &Question, answer: &str, context: &str) -> Self {
        Self {
            blocks: question.resume_with_context(answer, context),
            answer: Some(answer.into()),
            plan: question.kind == QuestionKind::Plan,
            delivery_seed: None,
            recalled: Vec::new(),
        }
    }

    pub(super) fn approval(&self) -> bool {
        self.plan && self.answer.as_deref() == Some(crate::tool::plan::APPROVE)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Range {
    pub previous: Option<String>,
    pub prefix_start: u64,
    pub dependency: Option<RevisionRef>,
    pub device: u64,
    pub inode: u64,
    pub start_length: u64,
    pub start_digest: String,
    pub opening: TaskOpening,
}

impl Range {
    pub fn verify_current(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        let len = bytes.len() as u64;
        ensure!(
            self.read(path, len)? == bytes && open_nofollow(path, false)?.metadata()?.len() == len,
            "task source changed"
        );
        Ok(())
    }

    pub fn read(&self, path: &Path, length: u64) -> Result<Vec<u8>> {
        use std::io::Read;
        let file = open_nofollow(path, false)?;
        let meta = file.metadata()?;
        ensure!(
            meta.nlink() == 1
                && meta.dev() == self.device
                && meta.ino() == self.inode
                && length <= authority::SOURCE_MAX as u64
                && meta.len() >= length
                && length >= self.start_length,
            "task source replaced, aliased or truncated"
        );
        let mut bytes = Vec::with_capacity(length as usize);
        file.take(length).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == length
                && authority::digest(&bytes[..self.start_length as usize]) == self.start_digest,
            "task source prefix changed"
        );
        Ok(bytes)
    }
}

// Keep the original .session as the first claim. That keeps a chat or
// an older binary from taking this session. Every later claim is keyed
// by the one byte offset the preceding seal authorizes.
impl Frozen {
    pub fn claim(&self) -> PathBuf {
        claim(
            &self.request.authority,
            &self.session_id,
            self.range.as_ref().map_or(0, |r| r.prefix_start),
        )
    }
}

fn claim(root: &Path, session: &str, start: u64) -> PathBuf {
    let own = authority::digest(session.as_bytes());
    let suffix = if start == 0 {
        "session".into()
    } else {
        format!("task-range-{start}")
    };
    root.join(format!("{own}.{suffix}"))
}

impl SessionMemory {
    pub fn begin_task(
        &self,
        session: &Session,
        opening: TaskOpening,
        goal: &GoalRef,
    ) -> Result<SessionMemoryRun> {
        ensure!(
            session.meta.kind == Some(crate::session::SessionKind::Task),
            "task memory requires a task session"
        );
        ensure!(!opening.blocks.is_empty(), "task opening missing");
        let prompt = opening
            .answer
            .as_ref()
            .unwrap_or(&opening.blocks[0])
            .clone();
        ensure!(
            opening
                .answer
                .as_ref()
                .is_none_or(|a| a.len() <= MAX_PASSAGE_BYTES),
            "the answer exceeds the memory passage limit"
        );
        self.begin_recording(session, &prompt, goal, Some(opening))
    }

    pub(super) fn task_range(
        &self,
        session: &Session,
        bytes: &[u8],
        opening: TaskOpening,
    ) -> Result<Range> {
        let meta = open_nofollow(&session.path, false)?.metadata()?;
        let mut range = Range {
            previous: None,
            prefix_start: 0,
            dependency: None,
            device: meta.dev(),
            inode: meta.ino(),
            start_length: bytes.len() as u64,
            start_digest: authority::digest(bytes),
            opening,
        };
        range.verify_current(&session.path, bytes)?;
        let sid = &session.meta.id;
        let mut path = claim(&self.authority.root, sid, 0);
        if !authority::claim_exists(&path)? {
            ensure!(
                range.opening.answer.is_none(),
                "the asking run has no task seal"
            );
            return Ok(range);
        }
        let db = self.memory()?;
        loop {
            authority::private(&path, false)?;
            let id = String::from_utf8(authority::read(&path, 128)?)?;
            ensure!(
                authority::claim_exists(&self.authority.file(&id, "seal")?)?,
                "a task recording is already in progress or unfinished"
            );
            let (mut seal, revision) = self.authority.seal(&id)?;
            let Some(end) = seal.length else {
                anyhow::bail!("this task session has a whole-file seal");
            };
            let old = self.authority.check_seal(&id, &seal)?;
            let prior = old
                .range
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("task range missing"))?;
            ensure!(
                old.session_id == *sid
                    && old.source == session.path
                    && old.workspace == self.execution_workspace()?
                    && prior.previous == range.previous
                    && prior.prefix_start == range.prefix_start
                    && prior.dependency == range.dependency
                    && prior.device == range.device
                    && prior.inode == range.inode
                    && end > range.prefix_start
                    && end <= range.start_length
                    && authority::digest(&bytes[..end as usize]) == seal.source_digest,
                "task range chain changed"
            );
            seal.payload.binding.revision = revision;
            let receipt = db.retained_ordinary_capture(&seal.payload, &self.access())?;
            range.previous = Some(id);
            range.dependency = Some(receipt.projection);
            range.prefix_start = end;
            path = claim(&self.authority.root, sid, end);
            if !authority::claim_exists(&path)? {
                break;
            }
        }
        ensure!(
            range.prefix_start == range.start_length,
            "the task transcript has an unsealed tail"
        );
        Ok(range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::{append_user_text, StopCause},
        message::{Block, Message},
        questions::QuestionStore,
        session::{Record, RunConfig, RunStats, SessionKind, SessionMeta},
        testdir::TestDir,
        tool::ToolCtx,
    };
    use serde_json::json;
    use std::fs;

    struct Board {
        dir: TestDir,
        memory: SessionMemory,
        session: Session,
        goal: GoalRef,
    }

    impl Board {
        fn new() -> Result<Self> {
            let dir = TestDir::new("ranges");
            let root = dir.canonicalize()?;
            let workspace = root.join("work");
            fs::create_dir(&workspace)?;
            let memory = SessionMemory::open(&crate::memory_home::initialize(&root)?, &workspace)?;
            let session = Session::create(
                &root.join("sessions"),
                SessionMeta {
                    id: Session::new_id(),
                    created_at: chrono::Utc::now(),
                    provider: "fixture".into(),
                    model: "fixture".into(),
                    workspace,
                    title: None,
                    kind: Some(SessionKind::Task),
                },
            )?;
            let goal: GoalRef = "task:task-1".parse()?;
            session.append(&Record::GoalAnchor {
                goal: Some(goal.clone()),
            })?;
            Ok(Self {
                dir,
                memory,
                session,
                goal,
            })
        }

        fn config(&self) -> Result<()> {
            self.session.append(&Record::Config(RunConfig {
                workspace: self.session.meta.workspace.clone(),
                ..Default::default()
            }))
        }

        fn end(&self, cause: StopCause) -> Result<()> {
            self.session.append(&Record::Taint(Default::default()))?;
            self.session.append(&Record::Outcome(RunStats {
                stop_cause: Some(cause),
                ..Default::default()
            }))
        }

        fn park(&self) -> Result<String> {
            let run = self
                .memory
                .begin(&self.session, "Count gaskets", &self.goal)?;
            assert!(self
                .memory
                .begin(&self.session, "Count lamps", &self.goal)
                .is_err());
            self.config()?;
            self.session
                .append(&Record::Message(Message::user("Count gaskets")))?;
            self.session
                .append(&Record::Message(Message::assistant(vec![Block::ToolUse {
                    id: "ask".into(),
                    name: "ask_user".into(),
                    input: json!({"question":"Which crates?"}),
                }])))?;
            let mut tail = Message::user("");
            tail.content = vec![Block::ToolResult {
                tool_use_id: "ask".into(),
                content: "Parked".into(),
                is_error: false,
            }];
            tail.tool_provenance.insert("ask".into(), false);
            self.session.append(&Record::Message(tail))?;
            self.end(StopCause::Parked)?;
            assert_eq!(
                self.memory.finish(&run).status,
                SessionMemoryStatus::Retained
            );
            Ok(run.id)
        }
    }

    #[tokio::test]
    async fn parked_answer_survives_append_without_recapturing_or_recalling_history() -> Result<()>
    {
        for rewrite in [false, true] {
            let b = Board::new()?;
            let first = b.park()?;
            let m = &b.memory;
            let s = &b.session;
            let q = QuestionStore::open(b.dir.join("questions"))?.park(
                "Which crates?",
                vec![],
                &s.meta.id,
                Some("task-1".into()),
                None,
                Default::default(),
                None,
            )?;
            let answer = "  The blue crates.\nKeep the lids.  ";
            let run = m.begin_task(s, TaskOpening::owner_answer(&q, answer), &b.goal)?;
            assert!(m.begin(s, "Other start", &b.goal).is_err());
            b.config()?;
            let mut convo = Session::read(&s.path)?.convo;
            let before = convo.messages.clone();
            if rewrite {
                convo.messages[0] = Message::user("Earlier text changed");
                convo.messages[1] = Message::assistant(vec![Block::text("Earlier reply changed")]);
            }
            for block in q.resume_text(answer) {
                append_user_text(&mut convo.messages, block);
            }
            convo.push(Message::assistant(vec![
                Block::text("Counted the lamps"),
                Block::ToolUse {
                    id: "count".into(),
                    name: "fs_list".into(),
                    input: json!({}),
                },
            ]));
            s.record_run(&before, &convo)?;
            b.end(StopCause::Stopped)?;
            assert_eq!(m.finish(&run).status, SessionMemoryStatus::Retained);
            let (seal, _) = m.authority.seal(&run.id)?;
            let ps = &seal.payload.originals;
            assert_eq!(ps.len(), 4);
            assert_eq!(
                ps[0].text,
                "You asked: Which crates?\n\nThe owner answers: "
            );
            assert_eq!(ps[0].external, Some(true));
            assert_eq!(ps[1].text, answer);
            assert_eq!(ps[1].external, Some(false));
            assert_eq!(ps[1].kind, PassageKind::UserRequest);
            assert!(ps[1].pointer.starts_with(if rewrite {
                "/messages/2/content/2/"
            } else {
                "/blocks/1/"
            }));
            assert_eq!(ps[2].text, "Counted the lamps");
            assert_eq!(ps[2].external, Some(true));
            assert_eq!(ps[3].external, Some(true));
            assert_eq!(m.learning_run_sources(&run.id, 0)?.len(), 4);
            assert_eq!(m.retry(&first).status, SessionMemoryStatus::Retained);
            assert_eq!(m.learning_run_sources(&first, 0)?.len(), 3);

            // Positive control with the identical query, workspace and
            // authority. A broken reader returning nothing cannot pass.
            let other = Session::create(
                &b.dir.join("sessions"),
                SessionMeta {
                    id: Session::new_id(),
                    ..s.meta.clone()
                },
            )?;
            other.append(&Record::GoalAnchor {
                goal: Some(b.goal.clone()),
            })?;
            let ctx = ToolCtx::default().with_workspace(s.meta.workspace.clone());
            for (session, visible) in [(&other, true), (s, false)] {
                let recall = m.begin(session, "Check the crates", &b.goal)?;
                let tool = m.goal_memory(&recall)?;
                for (query, expected) in
                    [("gaskets", "Count gaskets"), ("lamps", "Counted the lamps")]
                {
                    let out = tool.call(json!({"memory":{"query":query}}), &ctx).await?;
                    assert!(!out.is_error, "{}", out.content);
                    assert_eq!(out.content.contains(expected), visible, "{}", out.content);
                }
                m.abandon_unsealed(&recall)?;
            }
            assert_eq!(m.retry(&run.id).status, SessionMemoryStatus::Retained);
            m.forget_session(&s.meta.id)?;
            assert!(
                fs::read_dir(&m.request.authority)?.all(|e| e.unwrap().file_name() == "identity")
            );
        }
        Ok(())
    }

    #[test]
    fn a_legacy_delivery_seed_still_verifies() -> Result<()> {
        let b = Board::new()?;
        let old = serde_json::json!({
            "blocks": ["Pack gaskets"], "answer": null, "plan": false,
            "delivery_seed": "Pack gaskets with the old warning"
        });
        let opening: TaskOpening = serde_json::from_value(old.clone())?;
        let run = b.memory.begin_task(&b.session, opening, &b.goal)?;
        let frozen = b.memory.authority.frozen(&run.id)?;
        b.memory.authority.check_prefix(&frozen)?;
        assert_eq!(serde_json::to_value(frozen.range.unwrap().opening)?, old);
        Ok(())
    }

    #[test]
    fn approval_without_an_echo_keeps_the_prior_seed_outside() -> Result<()> {
        let b = Board::new()?;
        b.park()?;
        let mut q = QuestionStore::open(b.dir.join("questions"))?.park(
            "Count the crates?",
            vec![],
            &b.session.meta.id,
            None,
            None,
            Default::default(),
            None,
        )?;
        q.kind = QuestionKind::Plan;
        q.plan = Some(serde_json::from_str(
            r#"{"steps":[{"text":"Sort crates","by":"mecha"}],"questions":["Which colour?"],"owner_answers":["Blue"]}"#,
        )?);
        let answer = crate::tool::plan::APPROVE;
        let run =
            b.memory
                .begin_task(&b.session, TaskOpening::owner_answer(&q, answer), &b.goal)?;
        b.config()?;
        b.session.append(&Record::TaskApproval {
            block: Block::text(answer),
        })?;
        b.session.append(&Record::Extend {
            index: 2,
            blocks: q.resume_text(answer).into_iter().map(Block::text).collect(),
        })?;
        b.session
            .append(&Record::Message(Message::assistant(vec![Block::text(
                "Two crates",
            )])))?;
        b.end(StopCause::Completed)?;
        assert_eq!(b.memory.finish(&run).status, SessionMemoryStatus::Retained);
        let (seal, _) = b.memory.authority.seal(&run.id)?;
        let ps = seal.payload.originals;
        assert_eq!(ps.len(), 2);
        assert_eq!(ps[0].text, answer);
        assert_eq!(ps[0].external, Some(false));
        assert_eq!(ps[1].text, "Two crates");
        assert_eq!(ps[1].external, Some(true));
        Ok(())
    }

    #[test]
    fn changed_answer_cannot_be_credited_and_prior_seal_survives_abandon() -> Result<()> {
        let b = Board::new()?;
        let first = b.park()?;
        let q = QuestionStore::open(b.dir.join("questions"))?.park(
            "Which lamps?",
            vec![],
            &b.session.meta.id,
            None,
            None,
            Default::default(),
            None,
        )?;
        let run =
            b.memory
                .begin_task(&b.session, TaskOpening::owner_answer(&q, "Green"), &b.goal)?;
        b.config()?;
        b.session.append(&Record::Extend {
            index: 2,
            blocks: q.resume_text("Blue").into_iter().map(Block::text).collect(),
        })?;
        b.end(StopCause::Stopped)?;
        assert_eq!(
            b.memory.finish(&run).status,
            SessionMemoryStatus::Unavailable
        );
        b.memory.abandon_unsealed(&run)?;
        assert_eq!(b.memory.retry(&first).status, SessionMemoryStatus::Retained);
        let mut bytes = fs::read(&b.session.path)?;
        bytes[0] ^= 1;
        fs::write(&b.session.path, bytes)?;
        assert_eq!(
            b.memory.retry(&first).status,
            SessionMemoryStatus::Unavailable
        );
        Ok(())
    }

    #[test]
    fn a_legacy_task_claim_stays_whole_file() -> Result<()> {
        let b = Board::new()?;
        let m = &b.memory;
        let id = b.park()?;
        let mut f = m.authority.frozen(&id)?;
        let (mut seal, _) = m.authority.seal(&id)?;
        // Recreate the older begin and seal wire shape in a scratch authority.
        f.prefix =
            fs::read(&b.session.path)?[..f.range.take().unwrap().start_length as usize].to_vec();
        let bytes = serde_json::to_vec(&f)?;
        let old = authority::digest(&bytes);
        fs::write(f.claim(), &old)?;
        authority::write(&m.authority.file(&old, "begin")?, &bytes)?;
        seal.frozen_digest = old.clone();
        seal.payload.identity.check_id = old.clone();
        seal.payload.binding.locator = old.clone();
        seal.payload.criterion.as_mut().unwrap().confirmation_digest = old.clone();
        seal.length = None;
        let mut wire = serde_json::to_value(&seal)?;
        assert!(wire.get("length").is_none());
        let bytes = serde_json::to_vec(&seal)?;
        authority::write(&m.authority.file(&old, "seal")?, &bytes)?;
        authority::write(
            &m.authority.file(&old, "seal-hash")?,
            authority::digest(&bytes).as_bytes(),
        )?;
        m.authority.check_seal(&old, &m.authority.seal(&old)?.0)?;
        assert!(m
            .begin(&b.session, "Continue", &b.goal)
            .err()
            .unwrap()
            .to_string()
            .contains("whole-file seal"));
        b.config()?;
        assert!(m.authority.check_seal(&old, &seal).is_err());
        wire["length"] = json!("unknown");
        assert!(m
            .authority
            .check_seal(&old, &serde_json::from_value(wire)?)
            .is_err());
        Ok(())
    }
}
