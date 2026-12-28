//! The nightly walk. Never hold a database transaction over a model call.
use super::{eligible, writer::Snapshot};
use crate::memory_session::SessionMemory;
use crate::message::StopReason;
use crate::provider::{retry::ProviderError, Provider};
use crate::runmarker::RunMarkers;
use crate::session::{Marks, Session};
use anyhow::{ensure, Context, Result};
use std::fs;
use std::future::Future;
use std::path::Path;
use std::time::Duration;

#[derive(Default, Debug, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub selected: usize,
    pub failed: usize,
    pub unreadable: usize,
    pub entries: usize,
    pub usage: crate::message::Usage,
    pub completed: usize,
    pub error: Option<String>,
}

fn held(home: &Path, session: &str) -> Result<bool> {
    let root = crate::trigger::TriggerStore::default_root()?;
    for dir in [
        crate::runmarker::task_dir_under(home),
        crate::trigger::TriggerStore::locks_dir_at(&root),
    ] {
        let markers = RunMarkers::new(dir);
        let live = markers.live_names()?;
        ensure!(live.unreadable == 0, "unreadable run marker");
        for name in live.names {
            if markers
                .peek_checked(&name)?
                .is_some_and(|m| m.session.as_deref() == Some(session))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn refused(e: &anyhow::Error) -> bool {
    matches!(
        e.downcast_ref(),
        Some(ProviderError::Invalid(_) | ProviderError::ContextOverflow)
    ) || crate::provider::retry::overflow_text(&format!("{e:#}"))
}

fn ready(path: &Path, trial: bool) -> Result<Option<u64>> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        // Forgotten since the walk began. The others are still to be read.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    Ok((meta.is_file()
        && (trial
            || meta
                .modified()?
                .elapsed()
                .is_ok_and(|age| age >= Duration::from_secs(1800))))
    .then_some(meta.len()))
}

// The nightly asks for up to 40 sessions. Keep its old ceiling on model
// calls even when one of those sessions takes several nights to read.
const WINDOWS: usize = 40;

/// One notes writer at a time over a store.
struct WriterLock(fs::File);

impl WriterLock {
    fn take(store: &Path) -> Result<Self> {
        let file = fs::File::open(store)?;
        file.try_lock().context("another notes writer is running")?;
        Ok(Self(file))
    }
}

/// Unlocked in words and not only closed (`trigger::RunLock` has the same
/// rule): a program being started at that moment holds a copy of the
/// descriptor until it runs, and the next writer would be refused.
impl Drop for WriterLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// A preview lists the count without taking a seat or recording a read.
pub async fn write<F, S>(
    memory: &SessionMemory,
    provider: Option<(&dyn Provider, &str)>,
    limit: Option<usize>,
    seat: impl Fn() -> F,
) -> Result<Report>
where
    F: Future<Output = S>,
{
    let mut report = Report::default();
    if let Err(e) = walk(memory, provider, limit, seat, &mut report).await {
        // A later window can fail after the trial has already paid for
        // earlier ones. Keep their usage alongside the failure.
        if report.selected == 0
            || crate::session::SessionKind::test_override()
                != Some(crate::session::SessionKind::Experiment)
        {
            return Err(e);
        }
        report.failed += 1;
        report.error = Some(format!("{e:#}"));
    }
    Ok(report)
}

async fn walk<F, S>(
    memory: &SessionMemory,
    provider: Option<(&dyn Provider, &str)>,
    limit: Option<usize>,
    seat: impl Fn() -> F,
    report: &mut Report,
) -> Result<()>
where
    F: Future<Output = S>,
{
    let home = crate::work::mecha_home()?;
    // As with distill and the span index, only the ordinary session
    // directory. Personas have their own and incognito has no transcript.
    let dir = Session::default_dir()?;
    let trial = if crate::session::SessionKind::test_override()
        == Some(crate::session::SessionKind::Experiment)
    {
        let reference =
            crate::experiment::ExperimentRef::from_env().context("missing trial reference")?;
        Some(crate::experiment::notes_session(&home, &dir, &reference)?)
    } else {
        None
    };
    let _lock = if let Some((p, _)) = provider {
        ensure!(p.local(), "work notes require a local provider");
        Some(WriterLock::take(&crate::memory_home::dir(&home))?)
    } else {
        None
    };
    let mut kept = memory.notes_kept()?;
    let (sessions, unreadable) = Session::list_counting(&dir)?;
    report.unreadable = unreadable;
    // Oldest first, across nights as well as within one. The fold takes
    // store order for time, so a backlog read newest first would let an old
    // open item land on top of the later one that finished it.
    let mut remaining = WINDOWS;
    for (meta, path) in sessions.into_iter().rev() {
        if remaining == 0 || limit.is_some_and(|n| report.selected >= n) {
            break;
        }
        let selected = match &trial {
            Some(id) => {
                meta.kind == Some(crate::session::SessionKind::Experiment) && id == &meta.id
            }
            None => eligible(meta.kind),
        };
        if !selected {
            continue;
        }
        let Some(end) = ready(&path, trial.is_some())? else {
            continue;
        };
        if kept.resume(&meta.id).0 >= usize::try_from(end)?
            || held(&home, &meta.id)?
            || memory.notes_forgotten(&meta.id)?
        {
            continue;
        }
        let text = fs::read_to_string(&path)?;
        if text.len() as u64 != end || !text.ends_with('\n') {
            report.unreadable += 1;
            continue;
        }
        report.selected += 1;
        let Some((p, model)) = provider else { continue };
        let unchanged = || -> Result<bool> {
            Ok(path.try_exists()?
                && ready(&path, trial.is_some())? == Some(end)
                && !held(&home, &meta.id)?
                && !Marks::load(&dir)?.withdrawn(&meta.id)
                && !memory.notes_forgotten(&meta.id)?)
        };
        let snapshot = Snapshot::new(&text);
        while remaining > 0 {
            let Some(writer) = snapshot.window(&meta.id, &kept) else {
                break;
            };
            remaining -= 1;
            let pass = if let Some(mut request) = writer.request(model) {
                request.response_schema = p.structured_output().then(super::writer::envelope);
                let _seat = seat().await;
                if !unchanged()? {
                    break;
                }
                match p.complete(&request, None).await {
                    Ok(r) => {
                        report.usage.add(&r.usage);
                        if r.stop_reason == StopReason::EndTurn {
                            writer.finish(&r.message.text(), chrono::Utc::now())
                        } else {
                            report.error = Some(format!("writer stopped with {:?}", r.stop_reason));
                            writer.failed()
                        }
                    }
                    // This request will never be answered. Count it against
                    // the session.
                    Err(e) if refused(&e) => {
                        report.error = Some(format!("writer request refused: {e:#}"));
                        writer.failed()
                    }
                    // The server is down or busy, which says nothing about this
                    // session. Three such nights would give up on every one.
                    Err(e) => {
                        return Err(e.context("the model did not answer, so the pass stopped"))
                    }
                }
            } else {
                writer.finish(r#"{"operations":[]}"#, chrono::Utc::now())
            };
            if !unchanged()? {
                break;
            }
            memory.retain_notes(&pass)?;
            let failed = pass.failures > 0;
            report.failed += usize::from(failed);
            report.entries += pass.records.len();
            kept.passes.push(pass);
            if failed {
                report
                    .error
                    .get_or_insert_with(|| "invalid writer response".into());
                break;
            }
        }
        report.completed += usize::from(kept.offset(&meta.id) == usize::try_from(end)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{Block, CompletionRequest, CompletionResponse, Message};
    use crate::provider::StreamSink;
    use crate::session::{Record, SessionKind, SessionMeta};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn idle_requires_thirty_minutes_and_a_regular_file() -> Result<()> {
        let home = crate::work::tests::HomeGuard::new();
        let path = home.dir().join("transcript");
        let file = fs::File::create(&path)?;
        let now = std::time::SystemTime::now();
        file.set_modified(now - Duration::from_secs(1790))?;
        assert_eq!(ready(&path, false)?, None);
        file.set_modified(now - Duration::from_secs(1801))?;
        assert_eq!(ready(&path, false)?, Some(0));
        let link = home.dir().join("link");
        std::os::unix::fs::symlink(&path, &link)?;
        assert_eq!(ready(&link, false)?, None);
        assert_eq!(ready(&home.dir().join("gone"), false)?, None);
        Ok(())
    }

    /// The copy is made without starting a program, which would lend every
    /// other test's locks out too.
    #[test]
    fn a_finished_writer_lets_the_next_start_while_a_copy_of_its_descriptor_lives() -> Result<()> {
        let home = crate::work::tests::HomeGuard::new();
        let first = WriterLock::take(home.dir())?;
        let _copy = first.0.try_clone()?;
        assert!(WriterLock::take(home.dir()).is_err());
        drop(first);
        WriterLock::take(home.dir())?;
        Ok(())
    }

    #[test]
    fn a_writer_or_an_unreadable_marker_stops_the_read() -> Result<()> {
        let home = crate::work::tests::HomeGuard::new();
        let dir = crate::runmarker::task_dir_under(home.dir());
        let markers = RunMarkers::new(dir.clone());
        markers.mark_running_for("fixture", None, Some("owned"))?;
        assert!(held(home.dir(), "owned")?);
        assert!(!held(home.dir(), "another")?);
        fs::write(dir.join("broken.running"), "{")?;
        assert!(held(home.dir(), "another").is_err());
        Ok(())
    }

    struct Script {
        local: bool,
        calls: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl Provider for Script {
        fn local(&self) -> bool {
            self.local
        }
        fn id(&self) -> &str {
            "script"
        }
        fn default_model(&self) -> &str {
            "fixture"
        }
        fn structured_output(&self) -> bool {
            true
        }
        async fn complete(
            &self,
            req: &CompletionRequest,
            _: Option<&StreamSink>,
        ) -> Result<CompletionResponse> {
            assert!(req.local_only && req.tools.is_empty());
            assert!(req.response_schema.is_some());
            assert!(req.messages[0].text().contains("blue spool"));
            let i = self.calls.fetch_add(1, Ordering::SeqCst);
            match i {
                0 => return Err(ProviderError::Transport.into()),
                1 => return Err(ProviderError::ContextOverflow.into()),
                _ => {}
            }
            Ok(CompletionResponse {
                message: Message::assistant(vec![Block::text(r#"{"operations":[]}"#)]),
                stop_reason: if i == 2 {
                    StopReason::MaxTokens
                } else {
                    StopReason::EndTurn
                },
                usage: Default::default(),
                refusal: None,
                model: "fixture".into(),
                malformed_tool_args: 0,
            })
        }
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn only_idle_unheld_ordinary_sessions_are_read_locally() -> Result<()> {
        let guard = crate::work::tests::HomeGuard::new();
        let home = guard.dir();
        let memory = SessionMemory::open_for_recovery(&crate::memory_home::initialize(home)?)?;
        let create = |dir: &Path, id: &str, words: &str| -> Result<Session> {
            let session = Session::create(
                dir,
                SessionMeta {
                    id: id.into(),
                    kind: Some(SessionKind::Web),
                    title: None,
                    provider: "script".into(),
                    model: "fixture".into(),
                    workspace: home.into(),
                    created_at: chrono::Utc::now(),
                },
            )?;
            session.append(&Record::Message(Message::user(words)))?;
            Ok(session)
        };
        let age = |s: &Session| {
            fs::File::open(&s.path)?
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(1801))
        };
        age(&create(
            &home.join("personas/fixture/sessions"),
            "separate",
            "separate",
        )?)?;
        let s = create(&home.join("sessions"), "ordinary", "blue spool")?;
        let mut p = Script {
            local: false,
            calls: AtomicUsize::new(0),
        };
        let seat = || std::future::ready(());
        assert!(write(&memory, Some((&p, "m")), None, seat).await.is_err());
        p.local = true;
        let run = || write(&memory, Some((&p, "m")), None, seat);
        assert_eq!(run().await?.selected, 0);
        age(&s)?;
        let markers = RunMarkers::new(crate::runmarker::task_dir_under(home));
        markers.mark_running_for("fixture", None, Some("ordinary"))?;
        assert_eq!(run().await?.selected, 0);
        markers.clear("fixture");
        assert_eq!(write(&memory, None, None, seat).await?.selected, 1);
        assert_eq!(
            write(&memory, Some((&p, "m")), Some(0), seat)
                .await?
                .selected,
            0
        );
        assert!(memory.notes_kept()?.passes.is_empty());
        // A dead server is not the session's failure, or three such nights
        // would give up on it.
        assert!(run().await.is_err());
        assert!(memory.notes_kept()?.passes.is_empty());
        for _ in 0..2 {
            assert_eq!(run().await?.failed, 1);
            assert_eq!(memory.notes_kept()?.offset("ordinary"), 0);
        }
        assert_eq!(run().await?.failed, 0);
        assert_eq!(run().await?.selected, 0);
        assert_eq!(p.calls.load(Ordering::SeqCst), 4);
        assert_eq!(memory.notes_kept()?.stats().nothing, 1);
        memory.forget_session("ordinary")?;
        assert_eq!(run().await?.selected, 0);
        assert_eq!(p.calls.load(Ordering::SeqCst), 4);
        Ok(())
    }

    struct Quiet(std::sync::Mutex<Vec<String>>);
    #[async_trait::async_trait]
    impl Provider for Quiet {
        fn local(&self) -> bool {
            true
        }
        fn id(&self) -> &str {
            "quiet"
        }
        fn default_model(&self) -> &str {
            "fixture"
        }
        async fn complete(
            &self,
            req: &CompletionRequest,
            _: Option<&StreamSink>,
        ) -> Result<CompletionResponse> {
            let ask = req.messages[0].text();
            let word = ["first", "second", "third"]
                .into_iter()
                .find(|w| ask.contains(&format!("{w} spool")))
                .unwrap();
            let mut seen = self.0.lock().unwrap();
            seen.push(word.into());
            if ask.contains("retry once") && seen.len() == 2 {
                return Err(ProviderError::ContextOverflow.into());
            }
            Ok(CompletionResponse {
                message: Message::assistant(vec![Block::text(r#"{"operations":[]}"#)]),
                stop_reason: StopReason::EndTurn,
                usage: Default::default(),
                refusal: None,
                model: "fixture".into(),
                malformed_tool_args: 0,
            })
        }
    }

    /// Fails on the newest batch first, which read `third` on the first night.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn a_backlog_is_read_oldest_first_across_nights() -> Result<()> {
        let guard = crate::work::tests::HomeGuard::new();
        let home = guard.dir();
        let memory = SessionMemory::open_for_recovery(&crate::memory_home::initialize(home)?)?;
        for (i, word) in ["first", "second", "third"].into_iter().enumerate() {
            let created_at = chrono::Utc::now() - chrono::Duration::days(9 - i as i64);
            let session = Session::create(
                &home.join("sessions"),
                SessionMeta {
                    id: format!("{}-0000000{i}", created_at.format("%Y%m%dT%H%M%S")),
                    kind: Some(SessionKind::Web),
                    title: None,
                    provider: "quiet".into(),
                    model: "fixture".into(),
                    workspace: home.into(),
                    created_at,
                },
            )?;
            session.append(&Record::Message(Message::user(format!("{word} spool"))))?;
            fs::File::open(&session.path)?
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(1801))?;
        }
        let p = Quiet(Default::default());
        for _ in 0..3 {
            let report =
                write(&memory, Some((&p, "m")), Some(1), || std::future::ready(())).await?;
            assert_eq!(report.selected, 1);
        }
        assert_eq!(*p.0.lock().unwrap(), ["first", "second", "third"]);
        Ok(())
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn a_failed_window_stops_one_night_and_the_next_resumes_there() -> Result<()> {
        let guard = crate::work::tests::HomeGuard::new();
        let home = guard.dir();
        let memory = SessionMemory::open_for_recovery(&crate::memory_home::initialize(home)?)?;
        let session = Session::create(
            &home.join("sessions"),
            SessionMeta {
                id: "long".into(),
                kind: Some(SessionKind::Web),
                title: None,
                provider: "quiet".into(),
                model: "fixture".into(),
                workspace: home.into(),
                created_at: chrono::Utc::now(),
            },
        )?;
        let messages = ["first spool", "second spool retry once", "third spool"]
            .into_iter()
            .map(super::super::tests::long)
            .collect();
        session.append(&Record::Rewrite { messages })?;
        fs::File::open(&session.path)?
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(1801))?;
        let p = Quiet(Default::default());
        let run = || write(&memory, Some((&p, "m")), Some(1), || std::future::ready(()));
        let report = run().await?;
        assert_eq!((report.selected, report.failed), (1, 1));
        assert_eq!(*p.0.lock().unwrap(), ["first", "second"]);
        let report = run().await?;
        assert_eq!((report.selected, report.failed), (1, 0));
        assert_eq!(*p.0.lock().unwrap(), ["first", "second", "second", "third"]);
        assert_eq!(memory.notes_kept()?.passes.len(), 3);
        assert_eq!(run().await?.selected, 0);

        for n in 0..=WINDOWS {
            session.append(&Record::Message(Message::user(format!(
                "first spool {n} {}",
                "x".repeat(12_000)
            ))))?;
        }
        fs::File::open(&session.path)?
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(1801))?;
        p.0.lock().unwrap().clear();
        assert_eq!(run().await?.selected, 1);
        assert_eq!(p.0.lock().unwrap().len(), WINDOWS);
        assert_eq!(run().await?.selected, 1);
        assert_eq!(p.0.lock().unwrap().len(), WINDOWS + 1);
        Ok(())
    }
}
