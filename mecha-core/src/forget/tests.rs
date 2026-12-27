use super::*;
use crate::message::Message;
use crate::notification::{Notification, NotificationStore};
use crate::session::{Record, SessionKind};
use std::cell::RefCell;

const GONE: &str = "20260928T120000-deadbeef";
const KEPT: &str = "20260928T130000-cafef00d";
/// A phrase only the forgotten conversation ever said. Every copy of it — a
/// lesson, a log line, an appraisal's quote — is a trace.
const CANARY: &str = "the lighthouse keeper's violet umbrella";

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("mecha-forget-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

struct Graph {
    answer: RefCell<Vec<Result<GraphOutcome>>>,
    asked: RefCell<Vec<String>>,
}

impl Graph {
    fn answering(answers: Vec<Result<GraphOutcome>>) -> Self {
        Graph {
            answer: RefCell::new(answers),
            asked: RefCell::new(Vec::new()),
        }
    }
}

impl GraphRedactor for Graph {
    fn redact_session(&self, id: &str) -> Result<GraphOutcome> {
        self.asked.borrow_mut().push(id.to_string());
        self.answer.borrow_mut().remove(0)
    }
}

fn session(roots: &Roots, id: &str, workspace: &Path, said: &str) -> Session {
    std::fs::create_dir_all(workspace).unwrap();
    let s = Session::create(
        &roots.sessions,
        SessionMeta {
            id: id.into(),
            created_at: chrono::Utc::now(),
            provider: "scripted".into(),
            model: "m".into(),
            workspace: workspace.to_path_buf(),
            title: Some(format!("web: {said}")),
            kind: Some(SessionKind::Web),
        },
    )
    .unwrap();
    s.append(&Record::Message(Message::user(said))).unwrap();
    s
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Every file under `dir` whose bytes contain `needle`.
fn holding(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .file_name()
                .is_some_and(|n| n.to_string_lossy().contains(needle))
                || std::fs::read(&p).is_ok_and(|b| String::from_utf8_lossy(&b).contains(needle))
            {
                // A name is a copy too: `.agents/<id>.json`, `.archived/<id>`.
                out.push(p);
            }
        }
    }
    out
}

/// A home with every store holding one row from the conversation being
/// forgotten and one from a conversation that is not.
fn seeded(home: &Path) -> Roots {
    let roots = Roots::under(home);
    let gone_ws = home.join("work/web/chat-gone");
    let kept_ws = home.join("work/web/chat-kept");
    let gone = session(&roots, GONE, &gone_ws, CANARY);
    let kept = session(&roots, KEPT, &kept_ws, "an ordinary afternoon");
    // The owner's verdicts on each chat's pictures, each pinned by its
    // bytes; one picture verdicted in both chats stays for the kept one.
    let verdicts = crate::imagelearn::Store::in_home(home);
    let pictures = home.join("pictures");
    let gone_only = pictures.join("gone.png");
    let both = pictures.join("both.png");
    let kept_only = pictures.join("kept.png");
    write(&gone_only, CANARY);
    write(&both, "a picture both chats were shown");
    write(&kept_only, "an ordinary picture");
    // Opened as a surface opens one: through the directory as a workspace.
    let files = crate::workspace_files::WorkspaceFiles::open(&pictures).unwrap();
    for (chat, picture) in [
        (&gone, "gone.png"),
        (&gone, "both.png"),
        (&kept, "both.png"),
        (&kept, "kept.png"),
    ] {
        verdicts
            .record(
                &crate::imagelearn::Kept::assistant(chat),
                &crate::imagelearn::Act {
                    kind: crate::imagelearn::Kind::Up,
                    reason: None,
                    picture: &crate::imagelearn::Picture::open(&files, picture).unwrap(),
                    losers: &[],
                    share: None,
                },
                &crate::imagelearn::Settings::default(),
                chrono::Utc::now(),
            )
            .unwrap();
    }
    // The pictures the chat showed are its workspace's, gone with it; these
    // stand-ins are outside every store, and go before the forget.
    std::fs::remove_dir_all(&pictures).unwrap();
    // Both marked as experiments by the owner (ruling 4D).
    // The web chat's permission setting, beside each transcript.
    for id in [GONE, KEPT] {
        std::fs::write(roots.sessions.join(format!("{id}.mode")), "allow").unwrap();
    }
    for id in [GONE, KEPT] {
        crate::session::Marks::append(
            &roots.sessions,
            &crate::session::Mark {
                session_id: id.into(),
                action: crate::session::MarkAction::Experiment,
                at: chrono::Utc::now(),
                reason: None,
            },
        )
        .unwrap();
    }
    write(&gone_ws.join("inbox/photo.txt"), CANARY);
    let spill = crate::tool::session_spill_dir_under(home, &gone_ws);
    write(&spill.join("out-1.txt"), CANARY);
    // What each conversation's programs read (`tool::code::record`).
    let programs =
        crate::tool::code::record::Store::at(crate::tool::code::record::root_under(home));
    programs.put(GONE, CANARY).unwrap();
    programs.put(KEPT, "an ordinary read").unwrap();

    let o = &roots.outbox;
    write(
        &o.join("item-gone.json"),
        &format!(r#"{{"id":"item-gone","session_id":"{GONE}","args":{{"body":"{CANARY}"}}}}"#),
    );
    // The harness's forecasts of the owner's act on each session's draft.
    write(
        &crate::forecast::ledger(o),
        &format!(
            "{}\n{}\n",
            serde_json::json!({"item_id": "item-gone", "session_id": GONE, "at": "2026-09-28T00:00:00Z", "tool": "mail_send", "armed": false, "basis": 0}),
            serde_json::json!({"item_id": "item-kept", "session_id": KEPT, "at": "2026-09-28T00:00:00Z", "tool": "mail_send", "armed": false, "basis": 0}),
        ),
    );
    write(
        &o.join("item-kept.json"),
        &format!(r#"{{"id":"item-kept","session_id":"{KEPT}","args":{{}}}}"#),
    );
    write(
        &roots.questions.join("q1.json"),
        &format!(r#"{{"id":"q1","session_id":"{GONE}","question":"{CANARY}?"}}"#),
    );
    write(
        &roots.questions.join("q2.json"),
        &format!(r#"{{"id":"q2","session_id":"{KEPT}","question":"ok?"}}"#),
    );
    write(
        &roots.followups.join("f1.json"),
        &format!(r#"{{"id":"f1","session_id":"{GONE}","what":"{CANARY}"}}"#),
    );
    write(
        &roots.followups.join("f2.json"),
        &format!(r#"{{"id":"f2","session_id":"{KEPT}","what":"ok"}}"#),
    );
    // An accepted follow-up's workflow: the conversation's words as its
    // title, linked back only through the proposal id. And the kept
    // conversation's, which stays.
    write(
        &roots.workflows.join("followup-f1.json"),
        &format!(
            r#"{{"id":"followup-f1","title":"Follow-up: {CANARY}","session_id":"{GONE}","commitment":{{"party":"owner","source":"followup:f1","expectation":"{CANARY}"}}}}"#
        ),
    );
    write(
        &roots.workflows.join("followup-f2.json"),
        &format!(
            r#"{{"id":"followup-f2","title":"Follow-up: ok","session_id":"{KEPT}","commitment":{{"party":"owner","source":"followup:f2"}}}}"#
        ),
    );
    write(
        &roots.messages.join("hermes/m1.json"),
        &format!(r#"{{"id":"m1","from_session":"{GONE}","body":"{CANARY}"}}"#),
    );
    write(
        &roots.messages.join("hermes/m2.json"),
        &format!(r#"{{"id":"m2","from_session":"{KEPT}","body":"hi"}}"#),
    );
    // Received, not sent: `claim_pending` stamps the claiming session.
    write(
        &roots.messages.join("hermes/m3.json"),
        &format!(r#"{{"id":"m3","from_session":"{KEPT}","delivered_to":"{GONE}","body":"hello"}}"#),
    );
    write(&roots.messages.join(format!(".agents/{GONE}.json")), "{}");

    let l = &roots.learning;
    write(&l.join("reflections.jsonl"), &format!(
        "{{\"id\":\"refl-gone\",\"session_id\":\"{GONE}\",\"reflexion_text\":\"Always remember {CANARY}.\"}}\n\
         {{\"id\":\"refl-kept\",\"session_id\":\"{KEPT}\",\"reflexion_text\":\"Be brief.\",\"a_field_from_later\":1}}\n"
    ));
    write(&l.join("mined.jsonl"), &format!("{GONE}\n{KEPT}\n"));
    write(&l.join("distilled.jsonl"), &format!("{GONE}\n{KEPT}\n"));
    write(&l.join("mined_outbox.jsonl"), "item-gone\nitem-kept\n");
    write(
        &l.join("mined_passes.jsonl"),
        &format!("{{\"session\":\"{GONE}\",\"pass\":\"p\",\"bytes\":9}}\n{{\"session\":\"{KEPT}\",\"pass\":\"p\",\"bytes\":9}}\n"),
    );
    write(
        &l.join("validations.jsonl"),
        "{\"reflexion_id\":\"refl-gone\"}\n{\"reflexion_id\":\"refl-kept\"}\n",
    );
    write(
        &l.join("reflector_replies.jsonl"),
        &format!(
            "{{\"session_id\":\"{GONE}\",\"outcome\":\"skip\"}}\n\
         {{\"session_id\":\"{KEPT}\",\"outcome\":\"lesson\",\"reflexion_id\":\"refl-kept\"}}\n\
         {{\"item_id\":\"item-x\",\"outcome\":\"lesson\",\"reflexion_id\":\"refl-gone\"}}\n"
        ),
    );
    write(&l.join("validation-attempts.jsonl"), &format!(
        "{{\"reflexion_id\":\"refl-gone\",\"arms\":[{{\"text\":\"{CANARY}\"}}]}}\n{{\"reflexion_id\":\"refl-kept\",\"arms\":[]}}\n"
    ));
    // Corrections (`attempts`): an attempt and the owner's verdict on it in
    // the conversation being forgotten, an attempt in the one that is not,
    // and the record of the first having been handed to the second.
    write(
        &home.join("attempts/attempts.jsonl"),
        &format!(
            "{{\"attempt\":{{\"key\":\"k-gone\",\"session\":\"{GONE}\",\"turn\":0,\"when\":\"t\",\"asked\":\"{CANARY}\",\"calls\":[]}}}}\n\
             {{\"verdict\":{{\"key\":\"k-gone\",\"session\":\"{GONE}\",\"turn\":0,\"good\":false,\"source\":\"steer\",\"why\":\"{CANARY}\",\"about\":\"message:2\",\"when\":\"t\"}}}}\n\
             {{\"attempt\":{{\"key\":\"k-kept\",\"session\":\"{KEPT}\",\"turn\":0,\"when\":\"t\",\"asked\":\"an ordinary ask\",\"calls\":[]}}}}\n\
             {{\"handed\":{{\"to_session\":\"{KEPT}\",\"key\":\"k-gone\",\"session\":\"{GONE}\",\"turn\":0,\"about\":\"message:2\",\"at\":\"retraced\",\"when\":\"t\"}}}}\n"
        ),
    );
    // Artifact-task probe receipts (`probe.rs`): one per repeat, naming the
    // session replayed and the reflection measured.
    write(
        &l.join("artifact-probes/a-gone.json"),
        &format!(
            r#"{{"method":"artifact_task_repeat","session_id":"{GONE}","reflection_id":"refl-gone"}}"#
        ),
    );
    write(
        &l.join("artifact-probes/a-kept.json"),
        &format!(
            r#"{{"method":"artifact_task_repeat","session_id":"{KEPT}","reflection_id":"refl-kept"}}"#
        ),
    );
    // An interrupted rule change (`LearningStore::commit_rules`) whose live
    // rules have since moved, so forget's resume sets it aside, and one that
    // was already set aside: both carry a rule the forgotten reflection
    // alone argued, and the proposal that records it.
    let change = |run: &str| {
        format!(
            r#"{{"run":{{"id":"{run}","domain":"behavior","reflexions_processed":2,"rules_before":0,"rules_after":2,"created_at":"2026-09-28T06:00:00Z"}},"reflexion_ids":["refl-gone","refl-kept"],"rules":[{{"text":"Mind {CANARY}.","sources":["refl-gone"]}},{{"text":"Keep answers short.","sources":["refl-gone","refl-kept"]}}],"proposal":{{"id":"{run}","domain":"behavior","status":"accepted","reflexion_ids":["refl-gone","refl-kept"],"rules_before":[],"rules":[{{"text":"Mind {CANARY}.","sources":["refl-gone"]}}],"evidence":"e","created_at":"2026-09-28T06:00:00Z","resolved_at":null,"reason":null}},"rules_before":[]}}"#
        )
    };
    write(&l.join("commit.json"), &change("run-pending"));
    write(
        &l.join("commit.unfinished.20260928T070000.000Z.json"),
        &change("run-aside"),
    );
    write(
        &l.join("proposals/p-only.json"),
        &format!(
            r#"{{"id":"p-only","reflexion_ids":["refl-gone"],"rules":[{{"text":"Mind {CANARY}."}}]}}"#
        ),
    );
    // The realistic shape: a proposal *about* the learned set carries whole
    // rule values, so a removed rule's text sits in `rules` and
    // `rules_before` — and in a proposal that never argued from the
    // forgotten reflections at all.
    write(
        &l.join("proposals/p-both.json"),
        &format!(
            r#"{{"id":"p-both","reflexion_ids":["refl-gone","refl-kept"],"rules":[{{"text":"Mind {CANARY}.","sources":["refl-gone"]}},{{"text":"Keep answers short.","sources":["refl-gone","refl-kept"]}}],"rules_before":[{{"text":"Mind {CANARY}.","sources":["refl-gone"]}}]}}"#
        ),
    );
    write(
        &l.join("proposals/p-other.json"),
        &format!(
            r#"{{"id":"p-other","reflexion_ids":["refl-kept"],"rules":[],"rules_before":[{{"text":"Mind {CANARY}.","sources":["refl-gone"]}}]}}"#
        ),
    );
    write(&l.join("rules/behavior.learned.toml"), &format!(
        "[[rules]]\ntext = \"Mind {CANARY}.\"\nid = \"r-only\"\nsources = [\"refl-gone\"]\n\n\
         [[rules]]\ntext = \"Keep answers short.\"\nid = \"r-both\"\nsources = [\"refl-gone\", \"refl-kept\"]\n\n\
         [[rules]]\ntext = \"Predates lineage.\"\nid = \"r-old\"\n"
    ));
    write(
        &l.join("rules/behavior.user.toml"),
        "[[rules]]\ntext = \"The owner's own.\"\n",
    );
    write(
        &l.join("logs/nightly.log"),
        &format!(
        "distill: · {GONE} → ep-1\n  · [steer] Always remember {CANARY}.\nreflect: 2 session(s)\n"
    ),
    );
    write(
        &roots.harness.join("candidates/c1.json"),
        &format!(
            // The shapes `Measurement::record` writes: bare ids in lists, a
            // scalar `episode` in each divergence, the id inside caveat text,
            // and opaque per-arm receipts.
            r#"{{"id":"c1","measurement":{{"episodes":["{GONE}","{KEPT}"],"holdout_episodes":["{GONE}"],"divergence_detail":[{{"episode":"{GONE}","at":3}},{{"episode":"{KEPT}","at":1}}],"replay_caveats":["{GONE} — attached 2 times; replayed under the first config","{KEPT} — attached 2 times"],"arm_receipts":[{{"arm":"a","trace":{{"session":"{GONE}"}}}},{{"arm":"b","trace":{{"session":"{KEPT}"}}}}]}}}}"#
        ),
    );

    let a = &roots.appraisals;
    write(&a.join("appraisals.jsonl"), &format!(
        "{{\"session_id\":\"{GONE}\",\"interpretation\":\"{CANARY}\"}}\n{{\"session_id\":\"{KEPT}\"}}\n"
    ));
    // Records made during the run, a session-keyed ledger of their own.
    write(&a.join("in-run.jsonl"), &format!(
        "{{\"session_id\":\"{GONE}\",\"interpretation\":\"{CANARY}\"}}\n{{\"session_id\":\"{KEPT}\"}}\n"
    ));
    write(
        &a.join("scores.jsonl"),
        &format!("{{\"session_id\":\"{GONE}\"}}\n{{\"session_id\":\"{KEPT}\"}}\n"),
    );
    write(
        &a.join("counterfactuals.jsonl"),
        &format!("{{\"session_id\":\"{GONE}\",\"quote\":\"{CANARY}\"}}\n"),
    );
    // What became of an in-run record's expectation: ids and closed words.
    write(
        &a.join("verdicts.jsonl"),
        &format!("{{\"session_id\":\"{GONE}\"}}\n{{\"session_id\":\"{KEPT}\"}}\n"),
    );
    write(&roots.comparisons.join("comparisons.jsonl"), &format!(
        "{{\"id\":\"c-a\",\"pointers\":{{\"session_id\":\"{GONE}\"}}}}\n\
         {{\"id\":\"c-b\",\"pointers\":{{\"session_id\":\"{KEPT}\",\"reflection_id\":\"refl-gone\"}}}}\n\
         {{\"id\":\"c-c\",\"pointers\":{{\"session_id\":\"{KEPT}\"}}}}\n"
    ));
    write(
        &roots.closures.join("closures.jsonl"),
        &format!("{{\"task\":\"t1\",\"sessions\":[\"{GONE}\",\"{KEPT}\"],\"reason\":\"done\"}}\n"),
    );
    write(&roots.triggers.join("runs.jsonl"), &format!(
        "{{\"trigger\":\"briefing\",\"slot\":\"2026-09-28T07:00:00Z\",\"session_id\":\"{GONE}\",\"summary\":\"{CANARY}\"}}\n{{\"trigger\":\"briefing\",\"session_id\":\"{KEPT}\"}}\n"
    ));
    let bell = NotificationStore::open(NotificationStore::root_under(home)).unwrap();
    for (name, session, question) in [
        ("first", Some(GONE), "q1"),
        ("second", Some(KEPT), "q2"),
        ("question-only", None, "q1"),
    ] {
        let mut row = crate::trigger::RunRecord::started(name, None, false);
        row.status = crate::trigger::RunStatus::Waiting;
        row.session_id = session.map(str::to_owned);
        row.question_id = Some(question.into());
        bell.post(&Notification::of_trigger_run(&row).unwrap())
            .unwrap();
    }
    bell.mark_all_read(1).unwrap();
    write(
        &roots.workflows.join("w1.json"),
        &format!(
            r#"{{"id":"w1","title":"Weekly","session_id":"{GONE}","outbox":["item-gone","item-kept"],"questions":["q1","q2"],"events":[{{"at":"2026-09-28T12:00:00Z","kind":"started","detail":"{GONE}"}},{{"at":"2026-09-28T12:05:00Z","kind":"note","detail":"kept"}}],"verify_history":[{{"session":"{GONE}"}}]}}"#
        ),
    );
    write(
        &home.join("slack/threads/C1-1.json"),
        &format!(r#"{{"session_id":"{GONE}"}}"#),
    );
    write(
        &home.join("regression-sessions.txt"),
        &format!("{GONE}\n{KEPT}\n"),
    );
    // A stranger's request the forgotten conversation triaged: the request
    // stays, un-pointed, and loses its link to the draft that was removed.
    write(
        &roots.requests.join("0000000009-meeting.json"),
        &format!(
            r#"{{"id":9,"kind":"meeting","triage_session":"{GONE}","outbox":["item-gone","item-kept"]}}"#
        ),
    );
    // A mail thread whose reply the forgotten conversation drafted: the
    // thread is the owner's and stays; the drafting pointer goes.
    write(
        &roots.triage.join("acct-thread1.json"),
        &format!(r#"{{"thread":"thread1","verdict":"reply","draft_session":"{GONE}"}}"#),
    );
    crate::archive::archive(&roots.sessions, GONE, chrono::Utc::now()).unwrap();
    roots
}

#[test]
fn forgetting_leaves_no_trace_in_any_store_and_touches_nothing_else() {
    let home = scratch("everywhere");
    let roots = seeded(&home.0);
    let kept_before =
        std::fs::read_to_string(roots.sessions.join(format!("{KEPT}.jsonl"))).unwrap();
    let graph = Graph::answering(vec![Ok(GraphOutcome::Redacted(1))]);
    // Not vacuous: the fixture really does spread the session everywhere.
    let seeded_ids = holding(&home.0, GONE).len();
    let seeded_text = holding(&home.0, CANARY).len();
    assert!(
        seeded_ids >= 18 && seeded_text >= 12,
        "{seeded_ids} / {seeded_text}"
    );

    let report = forget(&roots, GONE, &graph).unwrap();

    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(report.complete);
    assert!(!roots.sessions.join(format!("{GONE}.mode")).exists());
    assert!(roots.sessions.join(format!("{KEPT}.mode")).exists());
    assert_eq!(*graph.asked.borrow(), vec![GONE.to_string()]);
    // The deleted session's forecast goes; the other's stays.
    let (left, _) = crate::forecast::load(&roots.outbox).unwrap();
    assert_eq!(
        left.iter().map(|f| f.item_id.as_str()).collect::<Vec<_>>(),
        vec!["item-kept"]
    );
    // The owner's mark goes with it; the other session's stays.
    let marks = crate::session::Marks::load(&roots.sessions).unwrap();
    assert!(!marks.withdrawn(GONE) && marks.withdrawn(KEPT));
    // The whole claim, asked of the bytes: nothing under the home names the
    // session or says what it said.
    assert_eq!(holding(&home.0, GONE), Vec::<PathBuf>::new());
    // Removing the first post would shift the clear onto the second.
    let bell = NotificationStore::at(NotificationStore::root_under(&home.0));
    let listing = bell.list(10).unwrap();
    assert_eq!((listing.posted, listing.unread), (3, 2));
    for item in listing.items {
        let n = item.notification;
        assert_eq!(item.read, n.name == "first");
        if n.name == "second" {
            assert_eq!(n.session.as_deref(), Some(KEPT));
            assert_eq!(n.question.as_deref(), Some("q2"));
        } else {
            assert_eq!((n.session, n.question), (None, None));
        }
    }
    assert_eq!(holding(&home.0, CANARY), Vec::<PathBuf>::new());
    assert_eq!(holding(&home.0, "refl-gone"), Vec::<PathBuf>::new());
    assert!(!home.0.join("work/web/chat-gone").exists());
    // What the forgotten session's programs read went with it, whole; the other
    // session's blob directory is untouched.
    assert!(!home.0.join("programs").join(GONE).exists());
    assert!(home.0.join("programs").join(KEPT).is_dir());
    // The pictures only it verdicted went (the CANARY one, checked above);
    // the one the kept chat verdicted too is still pinned.
    let pins = std::fs::read_dir(home.0.join("imagelearn/blobs"))
        .unwrap()
        .count();
    assert_eq!(pins, 2, "the kept chat's two pictures");
    assert!(report
        .removed
        .iter()
        .any(|(s, n)| s == "image verdicts" && *n == 2));

    // And everything that was not the session's is still there.
    assert_eq!(
        std::fs::read_to_string(roots.sessions.join(format!("{KEPT}.jsonl"))).unwrap(),
        kept_before
    );
    let reflections = std::fs::read_to_string(roots.learning.join("reflections.jsonl")).unwrap();
    assert!(
        reflections.contains("\"a_field_from_later\":1"),
        "a kept row lost a field this binary cannot name: {reflections}"
    );
    for (path, needle) in [
        ("outbox/item-kept.json", KEPT),
        ("questions/q2.json", KEPT),
        ("followups/f2.json", KEPT),
        ("messages/hermes/m2.json", KEPT),
        ("learning/mined.jsonl", KEPT),
        ("learning/distilled.jsonl", KEPT),
        ("learning/mined_outbox.jsonl", "item-kept"),
        ("learning/mined_passes.jsonl", KEPT),
        ("learning/validations.jsonl", "refl-kept"),
        ("learning/validation-attempts.jsonl", "refl-kept"),
        ("attempts/attempts.jsonl", "an ordinary ask"),
        ("imagelearn/events.jsonl", KEPT),
        ("learning/reflector_replies.jsonl", "refl-kept"),
        ("learning/artifact-probes/a-kept.json", "refl-kept"),
        (
            "learning/commit.unfinished.20260928T070000.000Z.json",
            "Keep answers short.",
        ),
        (
            "learning/commit.unfinished.20260928T070000.000Z.json",
            "refl-kept",
        ),
        ("learning/proposals/p-both.json", "Keep answers short."),
        ("learning/proposals/p-other.json", "refl-kept"),
        ("learning/rules/behavior.user.toml", "The owner's own."),
        ("learning/logs/nightly.log", "reflect: 2 session(s)"),
        ("learning/harness/candidates/c1.json", KEPT),
        ("appraisals/appraisals.jsonl", KEPT),
        ("appraisals/in-run.jsonl", KEPT),
        ("appraisals/scores.jsonl", KEPT),
        ("appraisals/verdicts.jsonl", KEPT),
        ("comparisons/comparisons.jsonl", "c-c"),
        ("closures/closures.jsonl", KEPT),
        ("triggers/runs.jsonl", KEPT),
        ("notifications/log.jsonl", KEPT),
        // The run row is the schedule marker; losing it re-fires the slot.
        ("triggers/runs.jsonl", "2026-09-28T07:00:00Z"),
        ("workflows/w1.json", "item-kept"),
        ("workflows/w1.json", "q2"),
        ("workflows/w1.json", "Weekly"),
        ("workflows/followup-f2.json", "followup:f2"),
        ("regression-sessions.txt", KEPT),
        ("requests/0000000009-meeting.json", "item-kept"),
        ("mail-triage/acct-thread1.json", "reply"),
    ] {
        let text = std::fs::read_to_string(home.0.join(path)).unwrap();
        assert!(
            text.contains(needle),
            "{path} lost what was not the session's: {text}"
        );
    }
    assert!(!roots.learning.join("proposals/p-only.json").exists());
    assert!(home.0.join("work/web/chat-kept").exists());

    // A rule the forgotten reflections alone argued for is gone — not
    // retired, which would quote it to the learner forever; one with other
    // support keeps it; one from before lineage is untouched.
    let rules = crate::learning::LearningStore::open(&roots.learning)
        .unwrap()
        .learned_rules("behavior")
        .unwrap();
    let ids: Vec<_> = rules.iter().map(|r| r.id.clone().unwrap()).collect();
    assert_eq!(ids, ["r-both", "r-old"]);
    assert_eq!(rules[0].sources, ["refl-kept"]);
    assert!(rules.iter().all(|r| r.retired_at.is_none()));
}

#[test]
fn a_store_that_fails_keeps_the_transcript_to_finish_next_time() {
    let home = scratch("retry");
    let roots = seeded(&home.0);
    let graph = Graph::answering(vec![
        Err(anyhow::anyhow!("mecha-graph: not found")),
        Ok(GraphOutcome::Redacted(1)),
    ]);

    let first = forget(&roots, GONE, &graph).unwrap();
    assert!(!first.complete);
    assert!(first.errors.iter().any(|e| e.starts_with("graph:")));
    assert!(
        !first.residue.iter().any(|r| r.contains("distilled.jsonl")),
        "the ledger line kept for the retry is not a field delete does not know"
    );
    // Set aside, not deleted: no listing sees it, and the retry still has it.
    let parked = roots.sessions.join(format!("{GONE}.jsonl.forgetting"));
    assert!(parked.exists());
    assert!(Session::list(&roots.sessions)
        .unwrap()
        .iter()
        .all(|(m, _)| m.id != GONE));
    // The draft is kept for the retry, so its "already mined" mark must be
    // too — or tonight's reflect mines the forgotten draft into a new lesson.
    assert!(roots.outbox.join("item-gone.json").exists());
    let mined = std::fs::read_to_string(roots.learning.join("mined_outbox.jsonl")).unwrap();
    assert!(
        mined.contains("item-gone"),
        "a kept draft lost its mined mark"
    );
    // The graph still owes the episode, so the ledger that says so stays.
    let distilled = std::fs::read_to_string(roots.learning.join("distilled.jsonl")).unwrap();
    assert!(distilled.contains(GONE));

    // Nothing lists it, so the doctor's reader must.
    assert_eq!(unfinished(&roots.sessions).unwrap(), [GONE]);

    let second = forget(&roots, GONE, &graph).unwrap();
    assert!(unfinished(&roots.sessions).unwrap().is_empty());
    assert!(second.complete, "{:?}", second.errors);
    assert!(!parked.exists());
    assert_eq!(holding(&home.0, GONE), Vec::<PathBuf>::new());
}

#[test]
fn a_distilled_session_with_no_graph_to_answer_is_not_forgotten() {
    // "There is no graph" is only an answer when nothing was ever sent to one.
    let home = scratch("absent");
    let roots = seeded(&home.0);
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(!report.complete);
    assert!(report.errors.iter().any(|e| e.contains("distilled")));
}

#[test]
fn a_shared_workspace_is_kept_and_said_to_be() {
    let home = scratch("shared");
    let roots = Roots::under(&home.0);
    let main = home.0.join("work/web/main");
    session(&roots, GONE, &main, CANARY);
    session(&roots, KEPT, &main, "later, same key");
    write(&main.join("notes.txt"), "the other conversation's file");

    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();

    assert!(report.complete, "{:?}", report.errors);
    assert!(main.join("notes.txt").exists());
    assert!(report
        .residue
        .iter()
        .any(|r| r.contains("shared with 1 other")));
}

#[test]
fn a_workspace_outside_mecha_is_never_touched() {
    let home = scratch("project");
    let project = scratch("project-dir");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &project.0, CANARY);
    write(&project.0.join("src/main.rs"), "fn main() {}");
    let spill = crate::tool::session_spill_dir_under(&home.0, &project.0.canonicalize().unwrap());
    write(&spill.join("out-1.txt"), CANARY);

    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();

    assert!(report.complete);
    assert!(project.0.join("src/main.rs").exists());
    assert!(report.residue.iter().any(|r| r.contains("are yours")));
    // But the spilled tool output is mecha's, not the project's: it goes.
    assert!(!spill.exists(), "the project conversation's spill was kept");
}

#[test]
fn a_writer_still_holding_a_forgotten_session_cannot_bring_it_back() {
    let home = scratch("writer");
    let roots = Roots::under(&home.0);
    let live = session(&roots, GONE, &home.0.join("work/web/chat-x"), CANARY);
    forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();

    assert!(live
        .append(&Record::Message(Message::user(CANARY)))
        .is_err());
    assert!(
        !live.path.exists(),
        "an append recreated a deleted transcript"
    );
}

#[test]
fn an_unknown_session_is_an_error_and_a_prefix_is_not_an_id() {
    let home = scratch("unknown");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/a"), CANARY);
    let graph = Graph::answering(vec![]);
    assert!(forget(&roots, "20260928T120000", &graph).is_err());
    assert!(forget(&roots, "../sessions", &graph).is_err());
    assert!(roots.sessions.join(format!("{GONE}.jsonl")).exists());
}

#[test]
fn a_store_config_relocates_is_the_one_purged() {
    // `[outbox] dir` / `[messages] dir`: asking only the environment would
    // purge a default that does not exist and call the store clean.
    let mut cfg = crate::config::Config::default();
    cfg.outbox.dir = Some(PathBuf::from("/data/outbox"));
    cfg.messages.dir = Some(PathBuf::from("/data/messages"));
    let roots = Roots::from_config(&cfg).unwrap();
    assert_eq!(roots.outbox, PathBuf::from("/data/outbox"));
    assert_eq!(roots.messages, PathBuf::from("/data/messages"));
    let plain = Roots::from_config(&crate::config::Config::default()).unwrap();
    assert_eq!(plain.outbox, Roots::from_env().unwrap().outbox);
}

#[test]
fn a_trace_in_a_field_delete_does_not_know_is_reported_not_hidden() {
    let home = scratch("unknown-field");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/a"), CANARY);
    // A store row that names the session somewhere no purge looks.
    write(
        &roots.questions.join("q9.json"),
        &format!(r#"{{"id":"q9","session_id":"{KEPT}","note":"see {GONE}"}}"#),
    );
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(report.complete);
    assert!(
        report
            .residue
            .iter()
            .any(|r| r.contains("q9.json") && r.contains("does not know")),
        "{:?}",
        report.residue
    );
}

#[test]
fn a_learning_failure_leaves_the_keys_so_the_retry_still_finds_their_rows() {
    // A rule file this binary cannot parse stops the learning purge part-way.
    // The reflections are the key every rule and ledger is found by; had they
    // gone first, the retry would find nothing by them and report clean.
    let home = scratch("learning-retry");
    let roots = seeded(&home.0);
    let rules = roots.learning.join("rules/behavior.learned.toml");
    let good = std::fs::read_to_string(&rules).unwrap();
    std::fs::write(&rules, "[[rules]\nthis is not toml").unwrap();
    let graph = Graph::answering(vec![
        Ok(GraphOutcome::Redacted(0)),
        Ok(GraphOutcome::Redacted(0)),
    ]);

    let first = forget(&roots, GONE, &graph).unwrap();
    assert!(!first.complete);
    assert!(first.errors.iter().any(|e| e.starts_with("learning store")));
    let reflections = std::fs::read_to_string(roots.learning.join("reflections.jsonl")).unwrap();
    assert!(
        reflections.contains("refl-gone"),
        "the key went before its rows"
    );
    assert!(
        roots.outbox.join("item-gone.json").exists(),
        "an outbox key went early"
    );

    std::fs::write(&rules, good).unwrap();
    let second = forget(&roots, GONE, &graph).unwrap();
    assert!(second.complete, "{:?}", second.errors);
    assert_eq!(holding(&home.0, "refl-gone"), Vec::<PathBuf>::new());
    assert_eq!(holding(&home.0, "item-gone"), Vec::<PathBuf>::new());
}

#[test]
fn a_peer_conversation_that_received_a_message_is_named_not_edited() {
    // A message this conversation sent was delivered into the recipient's
    // transcript, id and text both. That transcript is the peer's, so the
    // delete names it rather than rewriting someone else's conversation.
    let home = scratch("peer");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/a"), CANARY);
    session(
        &roots,
        KEPT,
        &home.0.join("work/web/b"),
        &format!("message from hermes (session {GONE}): {CANARY}"),
    );
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(report.complete);
    let peer = roots.sessions.join(format!("{KEPT}.jsonl"));
    assert!(
        std::fs::read_to_string(&peer).unwrap().contains(CANARY),
        "a peer's words were edited"
    );
    assert!(
        report
            .residue
            .iter()
            .any(|r| r.contains(&format!("{KEPT}.jsonl"))),
        "{:?}",
        report.residue
    );
}

#[test]
fn an_unreadable_header_says_its_workspace_was_not_found() {
    let home = scratch("headless");
    let roots = Roots::under(&home.0);
    std::fs::create_dir_all(&roots.sessions).unwrap();
    std::fs::write(
        roots.sessions.join(format!("{GONE}.jsonl")),
        "not a header\n",
    )
    .unwrap();
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(
        report
            .residue
            .iter()
            .any(|r| r.contains("header could not be read")),
        "{:?}",
        report.residue
    );
}

#[test]
fn comparisons_are_purged_in_a_home_that_never_reflected() {
    // `mecha sessions appraise` writes comparisons without ever creating the
    // learning store; the purge must depend only on the store it purges.
    let home = scratch("no-learning");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/a"), CANARY);
    write(
        &roots.comparisons.join("comparisons.jsonl"),
        &format!("{{\"id\":\"c1\",\"pointers\":{{\"session_id\":\"{GONE}\"}}}}\n"),
    );
    assert!(!roots.learning.exists());
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(report.complete, "{:?}", report.errors);
    assert!(report
        .removed
        .iter()
        .any(|(s, n)| s == "comparisons" && *n == 1));
    assert_eq!(holding(&home.0, GONE), Vec::<PathBuf>::new());
}

#[test]
fn a_workflows_started_event_is_blanked_so_no_other_run_is_credited() {
    // The board resolves which run an owner's close disposed of positionally:
    // the latest `started` before it. Dropping the forgotten run's `started`
    // would hand its close to the run before; blanking keeps the positions.
    let home = scratch("positional");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/a"), CANARY);
    write(
        &roots.workflows.join("w2.json"),
        &format!(
            r#"{{"id":"w2","events":[{{"at":"2026-09-28T10:00:00Z","kind":"started","detail":"{KEPT}"}},{{"at":"2026-09-28T11:00:00Z","kind":"owner_closed","detail":"a"}},{{"at":"2026-09-28T12:00:00Z","kind":"started","detail":"{GONE}"}},{{"at":"2026-09-28T13:00:00Z","kind":"owner_closed","detail":"b"}}]}}"#
        ),
    );
    forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(roots.workflows.join("w2.json")).unwrap())
            .unwrap();
    let events = v["events"].as_array().unwrap();
    assert_eq!(
        events.len(),
        4,
        "an event was dropped, shifting whose close is whose"
    );
    assert_eq!(events[0]["detail"], KEPT);
    assert_eq!(events[2]["kind"], "started");
    assert_eq!(events[2]["detail"], "");
}

#[test]
fn an_edit_that_would_make_a_record_unreadable_is_refused_and_the_rest_go_on() {
    let home = scratch("typed-edit");
    let dir = home.0.join("rows");
    std::fs::create_dir_all(&dir).unwrap();
    let now = chrono::Utc::now();
    for id in ["a", "b"] {
        let w = crate::workflow::Workflow::new(id.into(), "Pack".into(), home.0.clone(), now);
        write(
            &dir.join(format!("{id}.json")),
            &serde_json::to_string(&w).unwrap(),
        );
    }
    let before = std::fs::read(dir.join("a.json")).unwrap();
    let e = edit_items_as::<crate::workflow::Workflow>(&dir, |v| {
        let key = if v["id"] == "a" { "title" } else { "notice" };
        v[key] = Value::Null;
        true
    })
    .unwrap_err();
    assert!(e.to_string().contains("a.json") && !e.to_string().contains("b.json"));
    assert_eq!(std::fs::read(dir.join("a.json")).unwrap(), before);
}

/// The live fault of 2026-12-22: the wait's session was nulled, so its file
/// could not be read, and every wait and follow-up stopped with it.
#[test]
fn a_wait_the_conversation_set_goes_whole_and_the_store_still_reads() {
    use crate::workflow::{Workflow, WorkflowStore};
    let home = scratch("wait");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/a"), CANARY);
    let store = WorkflowStore::at(&roots.workflows);
    let now = chrono::Utc::now();
    for (id, whose) in [("task-gone", GONE), ("task-kept", KEPT)] {
        let mut w = Workflow::new(id.into(), "Pack".into(), home.0.clone(), now);
        w.task_id = Some(id.into());
        w.session_id = Some(whose.into());
        w.state = "waiting".into();
        w.wait = Some(
            serde_json::from_value(serde_json::json!({
                "id":"wait-1","kind":"check","what":CANARY,"then":CANARY,"program":CANARY,
                "baseline":CANARY,"since":now,"deadline":now,"session":whose,"state":"waiting"
            }))
            .unwrap(),
        );
        store.create(w).unwrap();
    }
    forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    let rows = store.list().expect("every workflow still reads");
    assert_eq!(rows.len(), 2);
    let gone = rows.iter().find(|w| w.id == "task-gone").unwrap();
    assert!(gone.wait.is_none() && gone.state == "awaiting_owner");
    let kept = rows.iter().find(|w| w.id == "task-kept").unwrap();
    assert!(kept.waiting() && kept.state == "waiting");
    let raw = std::fs::read_to_string(roots.workflows.join("task-gone.json")).unwrap();
    assert!(!raw.contains(CANARY), "the wait's words went with it");
}

#[test]
fn a_workflows_failure_keeps_the_item_keys_so_the_retry_unlinks_them() {
    // The workflows store is unlinked by the outbox and question ids; were
    // the items removed first, a workflows failure would leave the retry
    // with no ids to unlink by, and the board would file the task urgent.
    use std::os::unix::fs::PermissionsExt;
    let home = scratch("workflows-retry");
    let roots = seeded(&home.0);
    let wf = roots.workflows.clone();
    std::fs::set_permissions(&wf, std::fs::Permissions::from_mode(0o555)).unwrap();
    let graph = Graph::answering(vec![
        Ok(GraphOutcome::Redacted(0)),
        Ok(GraphOutcome::Redacted(0)),
    ]);
    let first = forget(&roots, GONE, &graph).unwrap();
    std::fs::set_permissions(&wf, std::fs::Permissions::from_mode(0o700)).unwrap();
    if first.complete {
        // Running as root: the directory could not be made unwritable.
        return;
    }
    assert!(
        roots.outbox.join("item-gone.json").exists(),
        "an item key went before its links"
    );
    assert!(
        roots.questions.join("q1.json").exists(),
        "a question key went before its links"
    );
    let second = forget(&roots, GONE, &graph).unwrap();
    assert!(second.complete, "{:?}", second.errors);
    let w1 = std::fs::read_to_string(wf.join("w1.json")).unwrap();
    assert!(!w1.contains("item-gone") && !w1.contains("\"q1\""), "{w1}");
}

#[test]
fn an_unreadable_distill_ledger_is_owed_the_graph_not_read_as_clean() {
    // "Could not read" is not "never distilled": the graph may hold the
    // episode, so the delete must not report complete on a guess.
    let home = scratch("ledger-unreadable");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/a"), CANARY);
    std::fs::create_dir_all(roots.learning.join("distilled.jsonl")).unwrap();
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(!report.complete);
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.starts_with("distill ledger")),
        "{:?}",
        report.errors
    );
}

#[test]
fn an_unreadable_mailbox_keeps_the_transcript_for_the_retry() {
    // Unreadable is not "nothing there": the delete must not report clean,
    // remove the transcript, and leave the messages with no way to finish.
    use std::os::unix::fs::PermissionsExt;
    let home = scratch("mailbox-unreadable");
    let roots = seeded(&home.0);
    std::fs::set_permissions(&roots.messages, std::fs::Permissions::from_mode(0o000)).unwrap();
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Redacted(0))]),
    )
    .unwrap();
    std::fs::set_permissions(&roots.messages, std::fs::Permissions::from_mode(0o700)).unwrap();
    if report.errors.is_empty() && report.complete {
        return; // running as root: the directory could not be made unreadable
    }
    assert!(!report.complete);
    assert!(
        report.errors.iter().any(|e| e.starts_with("messages")),
        "{:?}",
        report.errors
    );
    assert!(roots
        .sessions
        .join(format!("{GONE}.jsonl.forgetting"))
        .exists());
}

#[test]
fn the_document_cache_is_named_because_delete_cannot_find_a_session_in_it() {
    let home = scratch("documents");
    let roots = Roots::under(&home.0);
    let main = home.0.join("work/web/main");
    session(&roots, GONE, &main, CANARY);
    // An extracted PDF, keyed by the file's hash — nothing in it names the
    // session that read it.
    write(
        &home.0.join("documents/0123abcd/layer.json"),
        r#"{"sha256":"0123abcd"}"#,
    );

    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();

    assert!(report.complete, "{:?}", report.errors);
    assert!(
        report
            .residue
            .iter()
            .any(|r| r.contains(&roots.documents.display().to_string())),
        "{:?}",
        report.residue
    );
}

#[test]
fn no_document_cache_is_not_named() {
    let home = scratch("no-documents");
    let roots = Roots::under(&home.0);
    let main = home.0.join("work/web/main");
    session(&roots, GONE, &main, CANARY);

    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();

    assert!(!report.residue.iter().any(|r| r.contains("documents")));
}

#[test]
fn a_relocated_document_cache_is_the_one_named() {
    let home = scratch("documents-moved");
    let mut roots = Roots::under(&home.0);
    let elsewhere = home.0.join("elsewhere/doc-cache");
    roots.documents = elsewhere.clone();
    let main = home.0.join("work/web/main");
    session(&roots, GONE, &main, CANARY);
    write(
        &elsewhere.join("0123abcd/layer.json"),
        r#"{"sha256":"0123abcd"}"#,
    );

    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();

    let shown = elsewhere.display().to_string();
    assert!(
        report.residue.iter().any(|r| r.contains(&shown)),
        "{:?}",
        report.residue
    );
}

/// An assistant chat's picture records go with it: its copy beside the
/// transcript and each index entry it last advanced, at the layout the web
/// chat stamps (`scene::assistant_slot`), while another chat's stay (review
/// of #597).
/// A draft's files are kept under their hash, which names no session: they
/// go with the conversation's drafts, and one another chat's draft still
/// pins stays.
#[test]
fn a_forgotten_chats_draft_files_go_and_a_shared_one_stays() {
    let home = scratch("carried");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/chat-gone"), CANARY);
    session(&roots, KEPT, &home.0.join("work/web/chat-kept"), "hello");
    let (only, shared) = ("a".repeat(64), "b".repeat(64));
    let files = crate::carried::store_dir(&roots.outbox);
    write(&files.join(&only), CANARY);
    write(&files.join(&shared), "both chats sent this");
    let pin = |sha: &str| serde_json::json!({"name": "f.txt", "size": 1, "sha256": sha});
    write(
        &roots.outbox.join("item-gone.json"),
        &serde_json::json!({"id": "item-gone", "session_id": GONE,
            "args": {"attachments": [pin(&only), pin(&shared)]}})
        .to_string(),
    );
    write(
        &roots.outbox.join("item-kept.json"),
        &serde_json::json!({"id": "item-kept", "session_id": KEPT,
            "args": {"attachments": [pin(&shared)]}})
        .to_string(),
    );
    let graph = Graph::answering(vec![Ok(GraphOutcome::Redacted(0))]);
    let report = forget(&roots, GONE, &graph).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(
        !files.join(&only).exists(),
        "the forgotten chat's file stayed"
    );
    assert!(
        files.join(&shared).exists(),
        "another chat's draft lost its file"
    );
    assert!(holding(&home.0, CANARY).is_empty());
}

#[test]
fn an_assistant_chats_scene_records_go_with_it() {
    use crate::scene::{assistant_slot, hash, Scene};
    let home = scratch("scene");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/chat-gone"), CANARY);
    session(&roots, KEPT, &home.0.join("work/web/chat-kept"), "hello");
    let picture = |b: &[u8], chat: &str| Scene {
        picture: Some(hash(b)),
        chat: Some(chat.into()),
        ..Scene::default()
    };
    assistant_slot(&roots.sessions, KEPT)
        .land(&picture(b"kept", KEPT))
        .unwrap();
    assistant_slot(&roots.sessions, GONE)
        .land(&picture(b"gone", GONE))
        .unwrap();
    let copy = roots.sessions.join(format!("{GONE}.scene.json"));
    // Its saved picture prompts go too; another chat's stay.
    let prompts = roots.sessions.join(format!("{GONE}.prompts.log"));
    let kept_prompts = roots.sessions.join(format!("{KEPT}.prompts.log"));
    std::fs::write(&prompts, "{}\n").unwrap();
    std::fs::write(&kept_prompts, "{}\n").unwrap();
    let index = home.0.join("scene/index");
    assert!(copy.exists() && index.join(format!("{}.json", hash(b"gone"))).exists());

    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();

    assert!(report.complete, "{:?}", report.errors);
    // Its copy and its index entry: no latest is written (2026-10-27).
    assert!(
        report.removed.contains(&("scene".to_string(), 2)),
        "{:?}",
        report.removed
    );
    assert!(!copy.exists());
    assert!(!index.join(format!("{}.json", hash(b"gone"))).exists());
    assert!(
        index.join(format!("{}.json", hash(b"kept"))).exists(),
        "another chat's stays"
    );
    assert!(roots.sessions.join(format!("{KEPT}.scene.json")).exists());
    assert!(!prompts.exists());
    assert!(kept_prompts.exists());
}

/// The proposal records hold the conversation's words and go with it. The
/// job an accepted one became is the owner's: kept, and named so they can
/// decide. A job made again under the name by hand is not named at all.
#[test]
fn a_proposed_jobs_record_goes_and_the_job_it_became_is_kept_and_said() {
    use crate::job_proposal::{self, Acceptance, JobProposalStore};
    let home = scratch("proposed-jobs");
    let roots = Roots::under(&home.0);
    let ws = home.0.join("work/web/chat-gone");
    session(&roots, GONE, &ws, CANARY);
    session(
        &roots,
        KEPT,
        &home.0.join("work/web/chat-kept"),
        "an afternoon",
    );

    let now: chrono::DateTime<chrono::Utc> = "2026-12-07T12:00:00Z".parse().unwrap();
    let store = JobProposalStore::open(&roots.job_proposals).unwrap();
    let triggers = crate::trigger::TriggerStore::open(&roots.triggers).unwrap();
    let propose = |name: &str, session: &str| {
        let prompt = if session == GONE {
            CANARY
        } else {
            "an ordinary brief"
        };
        let asked =
            job_proposal::admit(name, "A summary", prompt, "@daily", chrono_tz::UTC, now).unwrap();
        store
            .propose(asked, chrono_tz::UTC, session, Default::default(), now)
            .unwrap()
    };
    let accept = |p: &job_proposal::JobProposal| {
        store
            .decide(&p.id, job_proposal::ACCEPTED, now, |p| {
                p.job = Some(p.name.clone());
                Ok(())
            })
            .unwrap()
    };
    // Accepted, and still the job it became.
    let became = accept(&propose("morning-summary", GONE));
    triggers
        .save(
            &job_proposal::trigger_for(&became, Acceptance::Owner, now),
            false,
        )
        .unwrap();
    // Accepted, then deleted and made again by hand under the same name.
    let remade = accept(&propose("remade", GONE));
    triggers
        .save(
            &crate::trigger::Trigger::new(
                "remade",
                "@daily".parse().unwrap(),
                "the owner's own words",
            ),
            false,
        )
        .unwrap();
    // Still waiting, and another conversation's.
    let waiting = propose("waiting", GONE);
    let theirs = propose("theirs", KEPT);

    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();

    assert!(report.complete, "{:?}", report.errors);
    assert!(report.removed.contains(&("proposed jobs".to_string(), 3)));
    for gone in [&became, &remade, &waiting] {
        assert!(store.get(&gone.id).is_err(), "{} was kept", gone.name);
    }
    assert!(store.get(&theirs.id).is_ok());
    // Both jobs are still jobs; only the one that is still the proposal's is
    // named, once, with the way to remove it.
    assert!(triggers.exists("morning-summary") && triggers.exists("remade"));
    let said: Vec<&String> = report
        .residue
        .iter()
        .filter(|r| r.contains("the job `"))
        .collect();
    assert_eq!(said.len(), 1, "{:?}", report.residue);
    assert!(said[0].contains("`morning-summary`") && said[0].contains("mecha trigger rm"));
    // The store itself holds no trace of the conversation.
    assert!(holding(&roots.job_proposals, GONE).is_empty());
    assert!(holding(&roots.job_proposals, CANARY).is_empty());
}

/// A proposed browse goes with its conversation, task and answer; another
/// conversation's stays, and one still running has nowhere to write.
#[test]
fn a_conversations_proposed_browses_go_with_it() {
    use crate::browse_proposal::{Answer, BrowseProposalStore};
    let home = scratch("proposed-browses");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/chat-gone"), CANARY);
    let now = chrono::Utc::now();
    let store = BrowseProposalStore::open(&roots.browse_proposals).unwrap();
    let propose = |task: &str, session: &str| {
        store
            .propose(
                task.into(),
                None,
                session,
                "call-1",
                Default::default(),
                now,
            )
            .unwrap()
    };
    let gone = propose(CANARY, GONE);
    let kept = propose("the weather", KEPT);
    let (_, run) = store.start(&gone.id, now).unwrap();

    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(report.complete, "{:?}", report.errors);
    assert!(report
        .removed
        .contains(&("proposed browses".to_string(), 1)));
    let late = Answer {
        text: CANARY.into(),
        is_error: false,
        external: true,
    };
    assert!(store.finish(run, late, now).is_err());
    assert!(store.get(&kept.id).is_ok());
    assert!(holding(&roots.browse_proposals, GONE).is_empty());
    assert!(holding(&roots.browse_proposals, CANARY).is_empty());
}

/// The steps of a conversation's browses go with it, pictures and all;
/// another conversation's stay.
#[test]
fn a_conversations_browser_steps_go_with_it() {
    use crate::browser::record::{list, Recorder, Step};
    let home = scratch("browser-runs");
    let roots = Roots::under(&home.0);
    session(&roots, GONE, &home.0.join("work/web/chat-gone"), CANARY);
    for (id, task) in [(GONE, CANARY), (KEPT, "the weather")] {
        let now = chrono::Utc::now();
        let r = Recorder::start(&roots.browser_runs, id, None, task, now).unwrap();
        r.step(Step::default(), Some(&[0xff, 0xd8, 0xff]));
    }
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(report.complete, "{:?}", report.errors);
    assert!(report
        .removed
        .contains(&("browser step records".to_string(), 1)));
    let (left, _) = list(&roots.browser_runs).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].run.session_id, KEPT);
    assert!(holding(&roots.browser_runs, CANARY).is_empty());
}

/// The episode file a home without the memory store keeps: the forgotten
/// session's lines go and another's stay.
#[test]
fn the_episode_file_loses_the_sessions_lines_and_keeps_the_rest() {
    let s = scratch("episodes");
    let roots = seeded(&s.0);
    let file = crate::tool::episodes::file_in(&s.0);
    write(
        &file,
        &format!(
            "{{\"session\":\"{GONE}\",\"call\":\"a\"}}\n{{\"session\":\"{KEPT}\",\"call\":\"a\"}}\n"
        ),
    );
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(
        report.removed.contains(&("episodes".to_string(), 1)),
        "{report:?}"
    );
    let left = std::fs::read_to_string(&file).unwrap();
    assert!(left.contains(KEPT) && !left.contains(GONE), "{left}");
}

/// A home with no memory store was asked and held nothing.
#[cfg(feature = "memory-prototype")]
#[test]
fn a_home_with_no_memory_store_is_asked_and_holds_nothing() {
    let s = scratch("memory-absent");
    let roots = seeded(&s.0);
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    assert!(
        report.removed.contains(&("memory".to_string(), 0)),
        "{report:?}"
    );
}

/// A memory store that is there and not whole may hold the session: the
/// forget says so and keeps the transcript to finish with, in a build that
/// can open one; a build that cannot names it as left.
#[test]
fn a_memory_store_that_cannot_be_opened_is_never_read_as_empty() {
    let s = scratch("memory-partial");
    let roots = seeded(&s.0);
    write(&crate::memory_home::db(&s.0), "not a store");
    let report = forget(
        &roots,
        GONE,
        &Graph::answering(vec![Ok(GraphOutcome::Absent)]),
    )
    .unwrap();
    if cfg!(feature = "memory-prototype") {
        assert!(
            report.errors.iter().any(|e| e.starts_with("memory:")),
            "{report:?}"
        );
        assert!(!report.complete);
        assert!(roots.sessions.join(format!("{GONE}.{FORGETTING}")).exists());
    } else {
        assert!(
            report.residue.iter().any(|r| r.starts_with("agent memory:")
                && r.contains("work notes")
                && r.contains("memory-prototype")),
            "{report:?}"
        );
    }
}

/// The outbox, the learned rules and the forecasts take these same files
/// without waiting, so a forget that is over must not read as one under way.
#[test]
fn a_finished_forget_frees_its_store_while_a_copy_of_its_descriptor_lives() {
    let dir = crate::testdir::TestDir::new("forget-lock");
    let held = lock_store(&dir).unwrap();
    let _copy = held.try_clone().unwrap();
    let other = std::fs::File::open(dir.join(".lock")).unwrap();
    assert!(other.try_lock().is_err());
    drop(held);
    other.try_lock().unwrap();
}
