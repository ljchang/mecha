//! The present human: live approvals and `ask_user`, routed to the page.
//!
//! The Slack connector proved the outbox right for an *absent* human; a page
//! open in a hand is a present one, and this module is what that buys. Both
//! shapes are one mechanism — a question posted to the session's event
//! stream, answered over one endpoint, or expiring into the honest refusal:
//!
//! - **Approval** (mode `ask`): the model's tool call parks in the approver
//!   until the page answers; a typed turn's card has no limit, a spoken
//!   turn's two minutes (`chat::card_limit`). A tap is a real
//!   `Decision::Allow`/`Deny` — the loop prefixes a deny with "Denied by the
//!   user:", so the learning miner sees a genuine correction. A timeout is
//!   `Blocked` — machine policy, never mined as a person's no.
//! - **Ask** (`ask_user`): the option-card sheet. Ten minutes, then the tool's
//!   own measured decline wording — never an invitation to guess.
//!
//! Routing rides the run's jail: one agent serves every session, but each
//! run's workspace is `…/work/web/<key>`, so the workspace's file name *is*
//! the session key ([`mecha_core::tool::ask::Asker::ask_in`] exists for
//! exactly this). The Slack cancel lesson is kept: cancelling a run also
//! drains its pending questions, because a run parked in `approve()` never
//! sees the cancel token.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::oneshot;

use mecha_core::config::PermissionMode;
use mecha_core::tool::ask::{Asker, Reply};
use mecha_core::tool::{Approver, Decision, ModeApprover, Tool, ToolCtx};

use super::chat::WireEvent;

/// How long a spoken turn's grant card waits. A typed turn's card has no
/// limit (`WebApprover::timeout`).
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
pub const ASK_TIMEOUT: Duration = Duration::from_secs(600);

/// What the page sent back for one question.
#[derive(Debug)]
pub enum Answer {
    Approve,
    Deny(String),
    Text(String),
    Decline,
}

/// One session's outstanding questions. Cheap to clone; the map is the state.
#[derive(Clone, Default)]
pub struct Questions {
    next: Arc<AtomicU64>,
    closed: Arc<AtomicBool>,
    pending: Arc<StdMutex<HashMap<u64, PendingQuestion>>>,
}

struct PendingQuestion {
    tx: oneshot::Sender<Answer>,
    /// The card as it went over the event stream — kept so a page that
    /// reloads mid-question (a locked phone kills the stream) gets the card
    /// back from the transcript read instead of a run silently parked on a
    /// question nobody can see.
    card: Option<WireEvent>,
}

impl Questions {
    fn open(&self) -> (u64, oneshot::Receiver<Answer>) {
        let qid = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        if let Ok(mut pending) = self.pending.lock() {
            if !self.closed.load(Ordering::Relaxed) {
                pending.insert(qid, PendingQuestion { tx, card: None });
            }
        }
        (qid, rx)
    }

    /// Keep the card beside its channel, for the reload path.
    fn remember(&self, qid: u64, card: WireEvent) {
        if let Ok(mut pending) = self.pending.lock() {
            if let Some(q) = pending.get_mut(&qid) {
                q.card = Some(card);
            }
        }
    }

    /// Every card still waiting — what the transcript read returns.
    pub fn cards(&self) -> Vec<WireEvent> {
        self.pending
            .lock()
            .map(|p| p.values().filter_map(|q| q.card.clone()).collect())
            .unwrap_or_default()
    }

    fn close(&self, qid: u64) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&qid);
        }
    }

    /// Answer one question. False when it is unknown — already answered from
    /// another device, expired, or invented.
    pub fn answer(&self, qid: u64, answer: Answer) -> bool {
        let sender = self.pending.lock().ok().and_then(|mut p| p.remove(&qid));
        match sender {
            Some(q) => q.tx.send(answer).is_ok(),
            None => false,
        }
    }

    /// Unlike cancelling one turn, shutdown also refuses later questions.
    /// Both the flag and pending map are changed under the insertion lock.
    pub fn shutdown(&self) {
        if let Ok(mut pending) = self.pending.lock() {
            self.closed.store(true, Ordering::Relaxed);
            pending.clear();
        }
    }

    /// Drop every outstanding question — the cancel path. A parked
    /// `approve()` resolves as `Blocked`, an `ask` as a decline; neither
    /// waits out its timeout against a run that is already stopping.
    pub fn drain(&self) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.clear();
        }
    }
}

/// The per-run approver: delegates to [`ModeApprover`] except in `ask` mode,
/// where the question goes to the page.
pub struct WebApprover {
    pub mode: Arc<StdMutex<PermissionMode>>,
    pub questions: Questions,
    pub events: tokio::sync::broadcast::Sender<WireEvent>,
    /// How long a card waits for its answer. `None` waits for the owner:
    /// the card stands until it is answered or the run is stopped, which
    /// drains it (the owner, 2026-12-12; a two-minute card expired 14
    /// times in one chat while its owner was reading what it asked). A
    /// spoken turn keeps a bound, since nobody on a call is looking at
    /// the page.
    pub timeout: Option<Duration>,
}

#[async_trait]
impl Approver for WebApprover {
    async fn approve(&self, tool: &dyn Tool, input: &serde_json::Value) -> Decision {
        let mode = self
            .mode
            .lock()
            .map(|m| *m)
            .unwrap_or(PermissionMode::ReadOnly);
        if mode != PermissionMode::Ask {
            // Read-only and allow are ModeApprover's exact semantics,
            // wording included — two spellings of a refusal would drift.
            return ModeApprover { mode }.approve(tool, input).await;
        }
        if tool.read_only() {
            return Decision::Allow;
        }
        self.ask(tool, input, None).await
    }

    /// Past the modes that would have *passed* the call — `Allow`, the
    /// read-only shortcut — on purpose: an escalation is the interlock asking
    /// a person about *this* call. Not past `ReadOnly`, which is a refusal
    /// the surface already made: an escalation narrows and never loosens,
    /// and the PR review of this change found the first version widening
    /// past it. The reason rides on the card as its question.
    async fn escalate(&self, tool: &dyn Tool, input: &serde_json::Value, why: &str) -> Decision {
        let mode = self
            .mode
            .lock()
            .map(|m| *m)
            .unwrap_or(PermissionMode::ReadOnly);
        if mode == PermissionMode::ReadOnly && !tool.read_only() {
            return ModeApprover { mode }.approve(tool, input).await;
        }
        self.ask(tool, input, Some(why.to_string())).await
    }

    /// A `prompt` rule puts *this* call on a card whatever the mode would
    /// have passed — `Allow`, the read-only shortcut — and not past
    /// `ReadOnly`, the same shape as `escalate`. This approver keeps no
    /// standing yes of its own, so the card is the whole difference.
    async fn consult(&self, tool: &dyn Tool, input: &serde_json::Value, why: &str) -> Decision {
        let mode = self
            .mode
            .lock()
            .map(|m| *m)
            .unwrap_or(PermissionMode::ReadOnly);
        if mode == PermissionMode::ReadOnly && !tool.read_only() {
            return ModeApprover { mode }.approve(tool, input).await;
        }
        self.ask(tool, input, Some(why.to_string())).await
    }

    /// A rule's `allow` stands in for the card, not for the mode: a
    /// read-only surface still refuses a write.
    async fn permit(&self, tool: &dyn Tool, input: &serde_json::Value) -> Decision {
        let mode = self
            .mode
            .lock()
            .map(|m| *m)
            .unwrap_or(PermissionMode::ReadOnly);
        ModeApprover { mode }.permit(tool, input).await
    }
}

/// A spoken turn's approver under `--voice-yes`: every answer the flag owns
/// is `ModeApprover { Allow }`'s, word for word, and one question still
/// reaches the page — a grant (`Approver::escalate_access`), which a yes
/// opens for the rest of the conversation and so is never the flag's to
/// give. Owner, 2026-10-18: the card shows in the chat hosting the call and
/// the turn waits for the tap; the interlock's `escalate` stays refused,
/// as it was, because no card was ever the plan for a send mid-call.
///
/// The wait is bounded by [`APPROVAL_TIMEOUT`], and in practice sooner:
/// with no page subscribed the card is only remembered for a reload, so an
/// unanswered grant can hold the turn silent for that long before it ends
/// `Blocked` — but the owner's next words barge in, and the cancel drains
/// the pending card ("cancelled before anyone answered") rather than
/// waiting it out.
pub struct VoiceApprover {
    pub page: WebApprover,
}

const VOICE_YES: ModeApprover = ModeApprover {
    mode: PermissionMode::Allow,
};

#[async_trait]
impl Approver for VoiceApprover {
    async fn approve(&self, tool: &dyn Tool, input: &serde_json::Value) -> Decision {
        VOICE_YES.approve(tool, input).await
    }

    async fn escalate(&self, tool: &dyn Tool, input: &serde_json::Value, why: &str) -> Decision {
        VOICE_YES.escalate(tool, input, why).await
    }

    async fn escalate_access(
        &self,
        tool: &dyn Tool,
        input: &serde_json::Value,
        why: &str,
    ) -> Decision {
        // Straight to the card, past the page's mode: nothing else on this
        // turn reads it (`approve` is the flag's), so a read-only page would
        // refuse a write grant outside the workspace while the same write
        // inside it ran unasked — and say "read-only" of a turn that is not
        // (review of #716).
        self.page.ask(tool, input, Some(why.to_string())).await
    }

    async fn consult(&self, tool: &dyn Tool, input: &serde_json::Value, why: &str) -> Decision {
        VOICE_YES.consult(tool, input, why).await
    }

    async fn permit(&self, tool: &dyn Tool, input: &serde_json::Value) -> Decision {
        VOICE_YES.permit(tool, input).await
    }
}

/// What an approval card shows: the whole call, and the essentials a
/// reviewer reads first. Both come from `Tool::review_input`, never the raw
/// input — the page renders `draft` up front and hides `args` behind a
/// toggle, so enriching only `args` left `web_open`'s card reading
/// `result a3f-9c01de.2` with the URL a tap away (found in review of #276).
/// A reviewer who cannot read what they are approving approves it anyway,
/// which is the failure this card exists to prevent.
fn card_view(
    tool: &dyn Tool,
    input: &serde_json::Value,
) -> (String, Option<super::chat::WireDraft>) {
    let shown = tool.review_input(input);
    (
        super::chat::clip_args(&shown),
        super::chat::WireDraft::of(&shown),
    )
}

impl WebApprover {
    async fn ask(
        &self,
        tool: &dyn Tool,
        input: &serde_json::Value,
        question: Option<String>,
    ) -> Decision {
        let (qid, rx) = self.questions.open();
        let (args, draft) = card_view(tool, input);
        let card = WireEvent::Question {
            qid,
            kind: "approval".into(),
            tool: Some(tool.name().to_string()),
            args: Some(args),
            draft,
            question,
            options: Vec::new(),
            // 0 is "no limit" on the wire.
            timeout_secs: self.timeout.map_or(0, |t| t.as_secs()),
        };
        self.questions.remember(qid, card.clone());
        let _ = self.events.send(card);

        let answered = match self.timeout {
            Some(limit) => tokio::time::timeout(limit, rx).await,
            None => Ok(rx.await),
        };
        let decision = match answered {
            Ok(Ok(Answer::Approve)) => Decision::Allow,
            Ok(Ok(Answer::Deny(reason))) => Decision::Deny(if reason.trim().is_empty() {
                "denied from the web surface".into()
            } else {
                reason
            }),
            // Decline/Text on an approval card should not happen; treat as
            // the machine's no rather than inventing a user's.
            Ok(Ok(_)) => Decision::Blocked("the approval was dismissed unanswered".into()),
            // Sender dropped: the run was cancelled out from under the card.
            Ok(Err(_)) => Decision::Blocked("the run was cancelled before anyone answered".into()),
            Err(_) => Decision::Blocked(format!(
                "nobody answered the approval request for {} within {}s — nothing is \
                 watching this run",
                tool.name(),
                self.timeout.map_or(0, |t| t.as_secs())
            )),
        };
        self.questions.close(qid);
        let _ = self.events.send(WireEvent::QuestionDone { qid });
        decision
    }
}

/// Handles to one session's question plumbing, looked up at ask time.
pub type SessionLookup = Arc<
    dyn Fn(
            &str,
        ) -> Option<(
            Questions,
            tokio::sync::broadcast::Sender<WireEvent>,
            Option<Arc<mecha_core::questions::ParkingAsker>>,
        )> + Send
        + Sync,
>;

/// The shared `ask_user` back-end: one instance on the shared agent, routing
/// each ask to the session that owns the calling run's jail.
pub struct WebAsker {
    /// Per-session plumbing, resolved at ask time: the card channel, the
    /// event stream, and — for a delegation — where a question goes when
    /// there is nobody there to read the card.
    ///
    /// **That fallback is why there is no mode switch.** "Interactive while
    /// the page is open, autonomous when it is closed" is the right behaviour
    /// and the wrong *implementation*: a backgrounded phone keeps its stream
    /// open, so a switch keyed on being connected gets the one case that
    /// matters wrong — page attached, nobody attending — and shows a card
    /// that expires into a refusal.
    ///
    /// So the card is offered whenever anyone might see it, and both ways of
    /// going unanswered end the same way: the question is stored and the run
    /// **ends**, holding no slot and no cached prefix, until an answer
    /// resumes the conversation. Waiting indefinitely costs nothing because
    /// nothing is left waiting.
    ///
    /// Absent for an ordinary chat and for voice, where a turn has a person's
    /// attention and a decline is the honest answer — and where the voice
    /// facade sends turns without subscribing to this stream at all, so an
    /// unwatched-means-park rule would park every spoken question.
    pub lookup: SessionLookup,
}

#[async_trait]
impl Asker for WebAsker {
    async fn ask(&self, _question: &str, _options: &[String]) -> Option<String> {
        // No context means no session to route to; the tool renders `None`
        // as its measured decline. Reachable only through a caller that
        // bypassed `ask_in`, which nothing in-tree does.
        None
    }

    async fn ask_in(&self, ctx: &ToolCtx, question: &str, options: &[String]) -> Option<String> {
        self.ask_about(ctx, question, options, None)
            .await
            .map(|r| r.text().to_string())
    }

    /// The one body: a card to a present person, or a park. Answers as a
    /// [`Reply`] because this asker does both, per question — a park note
    /// must not anchor the run on a goal nobody confirmed, and a parked
    /// question must carry the goal into the store so the resume can seed
    /// it (found on review: the default forwarded through `ask_in` and
    /// dropped both).
    async fn ask_about(
        &self,
        ctx: &ToolCtx,
        question: &str,
        options: &[String],
        goal: Option<&mecha_core::goal::GoalHypothesis>,
    ) -> Option<Reply> {
        // **A turn with nobody present parks at once** — a woken follow-up's
        // (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Unattended runs ask). Its
        // card would hold the turn's seat for ten minutes in front of nobody
        // and then decline; parked, the question waits in Tasks → Review
        // and the run ends. Before any routing, so no card is ever shown for
        // it, whoever happens to have the page open.
        if let Some(park) = &ctx.parks_questions {
            return park.ask_about(ctx, question, options, goal).await;
        }
        // The conversation the turn was stamped with. A resumed conversation
        // keeps its recorded workspace under a new key, so the directory name
        // routed its questions to the chat that directory was made for — the
        // owner saw a resumed thread's card land in main (2026-10-18).
        // Nothing stamped it: no conversation to route to, so decline (the
        // tool's measured ending, as for an unanswered card) rather than guess
        // from the directory name — the routing that sent an incognito card to
        // an ordinary chat (#321) and a resumed thread's card to main
        // (2026-10-18; review of #714).
        let key = ctx.conversation.clone()?;
        let (questions, events, park) = (self.lookup)(&key)?;

        // Nobody is subscribed, so a card would be shown to an empty room for
        // ten minutes and then resolve as a decline. Park it now instead: the
        // owner gets the question where they will actually find it, and the
        // run stops rather than carrying on having invented an answer.
        if let Some(park) = &park {
            if events.receiver_count() == 0 {
                return park.ask_about(ctx, question, options, goal).await;
            }
        }

        let (qid, rx) = questions.open();
        let card = WireEvent::Question {
            qid,
            kind: "ask".into(),
            tool: None,
            args: None,
            // An `ask_user` card is prose already; shaping it would be
            // inventing headers for a sentence.
            draft: None,
            question: Some(question.to_string()),
            options: options.to_vec(),
            timeout_secs: ASK_TIMEOUT.as_secs(),
        };
        questions.remember(qid, card.clone());
        let _ = events.send(card);

        let answer = match tokio::time::timeout(ASK_TIMEOUT, rx).await {
            Ok(Ok(Answer::Text(text))) => Some(text),
            // An approval-shaped answer to an ask card is a UI bug, not a
            // user's words; decline rather than fabricate.
            Ok(Ok(Answer::Approve)) | Ok(Ok(Answer::Deny(_))) | Ok(Ok(Answer::Decline)) => None,
            Ok(Err(_)) | Err(_) => None,
        };
        questions.close(qid);
        let _ = events.send(WireEvent::QuestionDone { qid });
        match (answer, &park) {
            (Some(text), _) => Some(Reply::Answered(text)),
            // Shown, and nobody answered — the owner walked away mid-question,
            // which is indistinguishable from never having been there. Same
            // ending, so the run does not have to guess which happened.
            (None, Some(park)) => park.ask_about(ctx, question, options, goal).await,
            (None, None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool whose argument is a pointer, as `web_open`'s handle is.
    struct Pointer;
    #[async_trait]
    impl Tool for Pointer {
        fn name(&self) -> &str {
            "web_open"
        }
        fn description(&self) -> &str {
            "opens a result"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn review_input(&self, input: &serde_json::Value) -> serde_json::Value {
            let mut shown = input.clone();
            shown["url"] = serde_json::json!("https://example.org/page");
            shown
        }
        async fn call(
            &self,
            _: serde_json::Value,
            _: &mecha_core::tool::ToolCtx,
        ) -> anyhow::Result<mecha_core::tool::ToolOutput> {
            unreachable!()
        }
    }

    /// The part of the card a reviewer sees first carries the URL, not only
    /// the handle. Fails on the first cut, which built `draft` from the raw
    /// input.
    #[test]
    fn the_visible_half_of_a_card_shows_what_the_call_points_at() {
        let (args, draft) = card_view(&Pointer, &serde_json::json!({"result": "a3f-9c01de.2"}));
        assert!(args.contains("https://example.org/page"), "{args}");
        let draft = draft.expect("a card with fields has essentials");
        let visible: Vec<&str> = draft
            .headers
            .iter()
            .chain(&draft.other)
            .map(|(_, v)| v.as_str())
            .chain(draft.body.as_deref())
            .collect();
        assert!(
            visible
                .iter()
                .any(|v| v.contains("https://example.org/page")),
            "{visible:?}"
        );
    }

    #[tokio::test]
    async fn shutdown_drops_pending_questions_and_refuses_later_ones() {
        let questions = Questions::default();
        let (_, pending) = questions.open();
        questions.shutdown();
        assert!(pending.await.is_err());
        let (_, late) = questions.open();
        assert!(tokio::time::timeout(Duration::from_millis(100), late)
            .await
            .unwrap()
            .is_err());
        assert!(questions.cards().is_empty());
    }

    use anyhow::Result;
    use mecha_core::tool::{Capabilities, ToolOutput};

    struct FakeTool {
        read_only: bool,
    }

    #[async_trait]
    impl Tool for FakeTool {
        fn name(&self) -> &str {
            "fake_write"
        }
        fn description(&self) -> &str {
            "test double"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn read_only(&self) -> bool {
            self.read_only
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }
        async fn call(&self, _input: serde_json::Value, _ctx: &ToolCtx) -> Result<ToolOutput> {
            Ok(ToolOutput::ok("unused"))
        }
    }

    fn approver(mode: PermissionMode, timeout: Duration) -> (WebApprover, Questions) {
        approver_waiting(mode, Some(timeout))
    }

    fn approver_waiting(
        mode: PermissionMode,
        timeout: Option<Duration>,
    ) -> (WebApprover, Questions) {
        let questions = Questions::default();
        let (events, _) = tokio::sync::broadcast::channel(16);
        (
            WebApprover {
                mode: Arc::new(StdMutex::new(mode)),
                questions: questions.clone(),
                events,
                timeout,
            },
            questions,
        )
    }

    /// A `WebAsker` over one session, keyed by the jail's file name, with
    /// an optional park behind it. The events sender is returned so a test
    /// can subscribe (a present person) or not (an empty room).
    fn asker(
        park: Option<Arc<mecha_core::questions::ParkingAsker>>,
    ) -> (
        WebAsker,
        Questions,
        tokio::sync::broadcast::Sender<WireEvent>,
        ToolCtx,
    ) {
        let questions = Questions::default();
        let (events, _) = tokio::sync::broadcast::channel(16);
        let (q, e) = (questions.clone(), events.clone());
        let lookup: SessionLookup = Arc::new(move |key: &str| {
            (key == "sess-w").then(|| (q.clone(), e.clone(), park.clone()))
        });
        let ctx = ToolCtx {
            workspace: std::path::PathBuf::from("/tmp/sess-w"),
            conversation: Some("sess-w".into()),
            ..ToolCtx::default()
        };
        (WebAsker { lookup }, questions, events, ctx)
    }

    /// A resumed conversation runs in the workspace of the chat it was
    /// recorded in, under its own key. Its question reaches its own page,
    /// never the chat that directory was first made for (2026-10-18: a
    /// resumed thread's `ask_user` card landed in main).
    #[tokio::test]
    async fn a_question_reaches_the_chat_that_asked_not_the_one_its_directory_names() {
        let mine = Questions::default();
        let main = Questions::default();
        let (mine_events, _) = tokio::sync::broadcast::channel(16);
        let (main_events, _) = tokio::sync::broadcast::channel(16);
        let mut rx = mine_events.subscribe();
        let _main_rx = main_events.subscribe();
        let (m, me, n, ne) = (
            mine.clone(),
            mine_events.clone(),
            main.clone(),
            main_events.clone(),
        );
        let lookup: SessionLookup = Arc::new(move |key: &str| match key {
            "resumed-1" => Some((m.clone(), me.clone(), None)),
            "main" => Some((n.clone(), ne.clone(), None)),
            _ => None,
        });
        let web = WebAsker { lookup };
        let ctx = ToolCtx {
            workspace: std::path::PathBuf::from("/tmp/web/main"),
            conversation: Some("resumed-1".into()),
            ..ToolCtx::default()
        };
        let q2 = mine.clone();
        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                if let WireEvent::Question { qid, .. } = event {
                    q2.answer(qid, Answer::Text("here".into()));
                    break;
                }
            }
        });
        // Bounded: misrouted, the question would wait on main's card.
        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            web.ask_about(&ctx, "Which folder?", &[], None),
        )
        .await
        .ok()
        .flatten();
        assert_eq!(reply, Some(Reply::Answered("here".into())));
        assert!(main.cards().is_empty(), "the question went to main");
    }

    /// A context no front end stamped declines rather than guessing a chat
    /// from its directory name, even when that name matches an open one
    /// (review of #714): a misroute shows one conversation's question in
    /// another.
    #[tokio::test]
    async fn an_unstamped_question_declines_instead_of_guessing() {
        let (web, questions, _events, ctx) = asker(None);
        let unstamped = ToolCtx {
            conversation: None,
            ..ctx
        };
        assert_eq!(
            unstamped.workspace.file_name().unwrap(),
            "sess-w",
            "the premise"
        );
        let reply = web.ask_about(&unstamped, "Which?", &[], None).await;
        assert_eq!(reply, None);
        assert!(questions.cards().is_empty());
    }

    fn scratch_park() -> Arc<mecha_core::questions::ParkingAsker> {
        let dir = std::env::temp_dir().join(format!(
            "mecha-webasker-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let store = mecha_core::questions::QuestionStore::open(dir).unwrap();
        Arc::new(mecha_core::questions::ParkingAsker::new(
            Arc::new(store),
            "sess-w",
            Some("task-w".into()),
        ))
    }

    /// The asker that does both, tested for which it does when: an empty
    /// room parks — the reply says so, and the parked question carries the
    /// goal — and a present person's text is an answer. The first review
    /// pass found this asker forwarding through a default that said
    /// "answered" on the park branch; `Reply` is what closes it, and this
    /// is what keeps it closed.
    #[tokio::test]
    async fn an_empty_room_parks_with_the_goal_and_a_person_answers() {
        use mecha_core::goal::{GoalHypothesis, GoalRef};
        let goal = GoalHypothesis {
            sentence: "ship it".into(),
            serves: Some(GoalRef::Task("task-w".into())),
        };
        // Nobody subscribed: a park, with the goal stored beside it.
        let park = scratch_park();
        let (web, _, _events, ctx) = asker(Some(park.clone()));
        let reply = web
            .ask_about(&ctx, "Which?", &[], Some(&goal))
            .await
            .unwrap();
        assert!(matches!(reply, Reply::Parked(_)), "{reply:?}");
        let parked = park.parked();
        assert_eq!(parked.len(), 1);

        // A person present: their text is an answer.
        let (web, questions, events, ctx) = asker(Some(scratch_park()));
        let mut rx = events.subscribe();
        let q2 = questions.clone();
        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                if let WireEvent::Question { qid, .. } = event {
                    q2.answer(qid, Answer::Text("the March one".into()));
                    break;
                }
            }
        });
        let reply = web
            .ask_about(&ctx, "Which?", &[], Some(&goal))
            .await
            .unwrap();
        assert_eq!(reply, Reply::Answered("the March one".into()));
    }

    /// A turn stamped as having nobody present parks at once, with the page
    /// open and subscribed, and puts no card up: a woken follow-up's question
    /// must not wait ten minutes in front of an empty room. Fails on the
    /// card path, which this test would sit in until its timeout.
    #[tokio::test]
    async fn a_turn_with_nobody_present_parks_without_a_card() {
        let (web, questions, events, ctx) = asker(None);
        let _watching = events.subscribe();
        let park = scratch_park();
        let ctx = ToolCtx {
            parks_questions: Some(Arc::clone(&park)),
            cancel: Some(tokio_util::sync::CancellationToken::new()),
            ..ctx
        };
        let reply = tokio::time::timeout(
            Duration::from_secs(5),
            web.ask_about(&ctx, "Which room?", &[], None),
        )
        .await
        .expect("an unattended ask waited on a card")
        .unwrap();
        assert!(matches!(reply, Reply::Parked(_)), "{reply:?}");
        assert_eq!(park.parked().len(), 1);
        assert!(questions.cards().is_empty(), "a card went up for nobody");
        assert!(ctx.cancel.as_ref().unwrap().is_cancelled(), "the run ends");
    }

    #[tokio::test]
    async fn read_only_mode_delegates_to_mode_approver_and_blocks() {
        let (approver, _) = approver(PermissionMode::ReadOnly, APPROVAL_TIMEOUT);
        let decision = approver
            .approve(&FakeTool { read_only: false }, &serde_json::json!({}))
            .await;
        assert!(
            matches!(decision, Decision::Blocked(_)),
            "a read-only run's refusal is machine policy, never a user's no"
        );
    }

    /// A read-only chat still asks the owner about `request_access`: the
    /// web chat opens read-only, and refusing the escalation there took away
    /// the only way the model had to ask (2026-10-18). The card carries the
    /// reason, and the owner's yes is the answer.
    #[tokio::test]
    async fn a_read_only_chat_still_asks_the_owner_for_a_grant() {
        use mecha_core::tool::Tool;
        let (approver, questions) = approver(PermissionMode::ReadOnly, Duration::from_secs(5));
        let mut rx = approver.events.subscribe();
        let q2 = questions.clone();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let seen2 = std::sync::Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                if let WireEvent::Question { qid, question, .. } = event {
                    *seen2.lock().unwrap() = question;
                    q2.answer(qid, Answer::Approve);
                    break;
                }
            }
        });
        let tool = mecha_core::tool::request_access::RequestAccess;
        let input = serde_json::json!({"path": "/srv/papers", "reason": "the review"});
        let why = tool
            .needs_a_person(&input, &mecha_core::tool::ToolCtx::default())
            .unwrap()
            .why;
        let decision = approver.escalate_access(&tool, &input, &why).await;
        assert!(matches!(decision, Decision::Allow), "{decision:?}");
        let shown = seen.lock().unwrap().clone().unwrap_or_default();
        assert!(shown.contains("outside its workspace"), "{shown}");
    }

    /// A spoken turn under `--voice-yes` puts a grant on the page's card and
    /// waits for the tap, while the flag still answers everything it owns
    /// and the interlock's ask stays refused with no card (owner,
    /// 2026-10-18). Before, the grant was refused at once like the send. A
    /// write grant included, on a page left read-only (review of #716).
    #[tokio::test]
    async fn a_spoken_turn_asks_the_page_for_a_grant_and_still_refuses_a_send() {
        // The page's default mode: a call ignores it, the grant door included.
        let (page, questions) = approver(PermissionMode::ReadOnly, Duration::from_secs(5));
        let mut rx = page.events.subscribe();
        let voice = VoiceApprover { page };
        let q2 = questions.clone();
        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                if let WireEvent::Question { qid, .. } = event {
                    q2.answer(qid, Answer::Approve);
                    break;
                }
            }
        });
        // A write tool's grant, which a read-only page's `escalate` refuses.
        let decision = voice
            .escalate_access(
                &FakeTool { read_only: false },
                &serde_json::json!({"path": "/srv/papers/notes.md"}),
                "outside its workspace",
            )
            .await;
        assert!(matches!(decision, Decision::Allow), "{decision:?}");

        let send = voice
            .escalate(
                &FakeTool { read_only: false },
                &serde_json::json!({}),
                "trifecta",
            )
            .await;
        assert!(matches!(send, Decision::Blocked(_)), "{send:?}");
        assert!(
            questions.cards().is_empty(),
            "a send's ask put a card up mid-call"
        );
        let write = voice
            .approve(&FakeTool { read_only: false }, &serde_json::json!({}))
            .await;
        assert!(matches!(write, Decision::Allow), "the flag still answers");
    }

    #[tokio::test]
    async fn an_unanswered_approval_expires_as_blocked_not_denied() {
        let (approver, _) = approver(PermissionMode::Ask, Duration::from_millis(30));
        let decision = approver
            .approve(&FakeTool { read_only: false }, &serde_json::json!({}))
            .await;
        match decision {
            Decision::Blocked(reason) => assert!(reason.contains("nobody answered")),
            other => panic!("timeout must be Blocked, got {other:?}"),
        }
    }

    /// A typed turn's card has no limit: it is still waiting well past
    /// what expired the bounded one above, says so on the wire (0), and
    /// the answer it gets then is the owner's. Stopping the run is what
    /// ends one nobody answers (`a_drained_question_resolves_as_blocked…`).
    #[tokio::test]
    async fn a_card_with_no_limit_waits_for_its_answer() {
        let (approver, questions) = approver_waiting(PermissionMode::Ask, None);
        let mut rx = approver.events.subscribe();
        let asking = tokio::spawn(async move {
            approver
                .approve(&FakeTool { read_only: false }, &serde_json::json!({}))
                .await
        });
        let qid = loop {
            if let WireEvent::Question {
                qid, timeout_secs, ..
            } = rx.recv().await.unwrap()
            {
                assert_eq!(timeout_secs, 0, "no limit is said as none");
                break qid;
            }
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!asking.is_finished(), "the card gave up on its own");
        assert_eq!(questions.cards().len(), 1);
        questions.answer(qid, Answer::Approve);
        assert!(matches!(asking.await.unwrap(), Decision::Allow));
        assert!(questions.cards().is_empty());
    }

    #[tokio::test]
    async fn an_answered_approval_allows_and_a_deny_carries_the_reason() {
        let (approver, questions) = approver(PermissionMode::Ask, Duration::from_secs(5));
        let mut rx = approver.events.subscribe();
        let q2 = questions.clone();
        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                if let WireEvent::Question { qid, .. } = event {
                    q2.answer(qid, Answer::Deny("wrong file".into()));
                    break;
                }
            }
        });
        let decision = approver
            .approve(&FakeTool { read_only: false }, &serde_json::json!({}))
            .await;
        match decision {
            Decision::Deny(reason) => assert_eq!(reason, "wrong file"),
            other => panic!("expected the user's deny, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn read_only_tools_never_generate_an_approval_card() {
        let (approver, questions) = approver(PermissionMode::Ask, Duration::from_millis(50));
        let decision = approver
            .approve(&FakeTool { read_only: true }, &serde_json::json!({}))
            .await;
        assert!(matches!(decision, Decision::Allow));
        assert!(questions.pending.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_pending_card_survives_for_the_reload_path_and_leaves_when_closed() {
        let (approver, questions) = approver(PermissionMode::Ask, Duration::from_millis(80));
        let handle = tokio::spawn(async move {
            approver
                .approve(&FakeTool { read_only: false }, &serde_json::json!({}))
                .await
        });
        // The card appears while the question waits…
        let mut waited = 0;
        while questions.cards().is_empty() && waited < 50 {
            tokio::time::sleep(Duration::from_millis(5)).await;
            waited += 1;
        }
        assert_eq!(
            questions.cards().len(),
            1,
            "the transcript must see the card"
        );
        let _ = handle.await;
        // …and is gone once it resolves (here: by timeout).
        assert!(
            questions.cards().is_empty(),
            "a resolved card must not linger"
        );
    }

    #[tokio::test]
    async fn a_drained_question_resolves_as_blocked_not_a_timeout_wait() {
        let (approver, questions) = approver(PermissionMode::Ask, Duration::from_secs(30));
        let q2 = questions.clone();
        let mut rx = approver.events.subscribe();
        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                if matches!(event, WireEvent::Question { .. }) {
                    q2.drain(); // the cancel path
                    break;
                }
            }
        });
        let started = std::time::Instant::now();
        let decision = approver
            .approve(&FakeTool { read_only: false }, &serde_json::json!({}))
            .await;
        assert!(matches!(decision, Decision::Blocked(_)));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a drained approval must not wait out its timeout"
        );
    }
}
