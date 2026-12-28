//! A board run has a private reader. Neither the board id nor the reader
//! is a model argument. The recorded session, not the process, owns receipts.
use super::*;
use crate::{
    agent::{Agent, Conversation, RecallHost, RunContext, Taint},
    session::{Record, Session},
    tool::Registry,
};
use std::sync::atomic::{AtomicBool, Ordering};

/// Outstanding choices and open work go first. Six short entries fit
/// beside two search hits. The byte cap also bounds long labels and quotes.
const OWN_ENTRIES: usize = 6;
const OWN_BYTES: usize = 4096;

/// SQLite row numbers change when an index is rebuilt. Keep entry ids and
/// digests of bodies instead, including when an entry has no vector.
#[derive(Default)]
pub(super) struct History {
    pub board: String,
    seen: Mutex<BTreeSet<String>>,
    pending: Mutex<Vec<String>>,
}

fn body_key(body: &str) -> String {
    let digest = crate::document::sha256_hex(squeezed(body).as_bytes());
    format!("body:{digest}")
}

impl History {
    fn load(session: &Session, board: String) -> Result<Self> {
        let mut seen = BTreeSet::new();
        for line in std::fs::read_to_string(&session.path)?.lines() {
            if line.contains("\"task_recall\"") {
                if let Record::TaskRecall { keys, .. } = serde_json::from_str(line)? {
                    seen.extend(keys);
                }
            }
        }
        Ok(Self {
            board,
            seen: Mutex::new(seen),
            ..Default::default()
        })
    }

    pub(super) fn exclude(&self, rows: &[Candidate], handed: &mut BTreeSet<Key>) {
        let seen = self.seen.lock().expect("task history");
        for row in rows {
            if row.memory.as_ref().is_some_and(|m| {
                matches!(m, Memory::Note(w) if w.board.as_ref() == Some(&self.board))
                    || seen.contains(&m.receipt())
            }) || seen.contains(&body_key(row.body()))
            {
                handed.insert(row.key.clone());
            }
        }
    }

    pub(super) fn keep(&self, entry: Option<String>, body: &str) {
        let mut seen = self.seen.lock().expect("task history");
        let mut pending = self.pending.lock().expect("task receipts");
        for key in entry.into_iter().chain([body_key(body)]) {
            if seen.insert(key.clone()) {
                pending.push(key);
            }
        }
    }
}

pub struct TaskRecall {
    index: Arc<Spans>,
    session: Session,
    reader: Agent,
    outside_due: AtomicBool,
}

impl TaskRecall {
    pub async fn new(
        mut index: Spans,
        session: &Session,
        task: &str,
        cx: &RunContext,
    ) -> Result<Self> {
        let saved = session.clone();
        // The board's bare id in, the writer's spelling out.
        let board = crate::work_notes::board_key(&crate::goal::GoalRef::Task(task.to_owned()))
            .context("a task has a board key")?;
        index.task = Some(Arc::new(
            tokio::task::spawn_blocking(move || History::load(&saved, board)).await??,
        ));
        let index = Arc::new(index);
        let mut registry = Registry::new();
        registry.insert(index.clone());
        let reader = crate::memory_runtime::host_reader(registry, cx)?;
        Ok(Self {
            index,
            reader,
            session: session.clone(),
            outside_due: AtomicBool::new(false),
        })
    }

    /// [`Spans::retraced`] for this task's session.
    pub fn retraced(&self) -> crate::agent::SuccessCue {
        self.index.retraced(self.session.meta.id.clone())
    }

    pub fn refresh(&self) {
        let index = self.index.clone();
        tokio::spawn(async move {
            if let Err(e) = index.refresh().await {
                tracing::warn!("could not refresh the task recall index: {e:#}");
            }
        });
    }

    /// A new process may have new entries for this board. Only the first
    /// run searches by name. A wake may already carry outside content.
    pub async fn opening(
        &self,
        cx: &RunContext,
        convo: &mut Conversation,
        name: Option<&str>,
        until: tokio::time::Instant,
    ) -> Vec<String> {
        self.outside_due
            .store(!convo.taint.untrusted, Ordering::Relaxed);
        let mut blocks = Vec::new();
        if let Some(text) = self.own(convo.taint.untrusted, false, until).await {
            convo.taint.private = true;
            blocks.push(text);
        }
        if let Some(name) = name {
            if let Some(text) =
                opening_search(&self.reader, cx, convo, &self.session.meta.id, name, until).await
            {
                blocks.push(text);
            }
        }
        blocks
    }

    async fn own(&self, outside: bool, after: bool, until: tokio::time::Instant) -> Option<String> {
        let source = self.index.notes.lock().ok()?.clone()?;
        let index = self.index.index.clone();
        let read = tokio::task::spawn_blocking(move || read_notes(&index, &source));
        let work = match tokio::time::timeout_at(until, read).await {
            Ok(Ok(work)) => work?,
            Ok(Err(e)) => {
                tracing::warn!("task notes reader failed: {e}");
                return None;
            }
            Err(_) => {
                tracing::warn!("task notes did not answer in time");
                return None;
            }
        };
        let history = self.index.task.as_ref()?;
        let zone = *self.index.zone.lock().ok()?;
        let seen = history.seen.lock().ok()?;
        let mut due: Vec<_> = work
            .into_iter()
            .rev()
            .filter(|w| {
                w.board.as_ref() == Some(&history.board)
                    && w.entry.session != self.session.meta.id
                    && (outside || w.entry.origin == Origin::Clean)
                    && (!after || w.entry.origin == Origin::Quarantined)
                    && !seen.contains(&w.entry.id)
                    && !seen.contains(&body_key(&w.entry.text))
            })
            .collect();
        drop(seen);
        due.sort_by_key(|w| {
            (
                !matches!(w.entry.kind, Kind::Open | Kind::Decided),
                std::cmp::Reverse(w.entry.created_at),
            )
        });
        let mut body = String::new();
        let mut distinct = BTreeSet::new();
        due.retain(|w| distinct.insert(body_key(&w.entry.text)));
        let mut external = false;
        let mut held = 0;
        // Reserve room for the count even if no complete entry fits.
        let reserve = crate::agent::outside_recall(TASK_STEM, NAME, "", false).len()
            + format!("{} more task entries left out.\n", due.len()).len();
        for w in &due {
            let line = w.render(zone);
            if held == OWN_ENTRIES {
                break;
            }
            // Counted below; a shorter one after it may still fit.
            if body.len() + line.len() + reserve > OWN_BYTES {
                continue;
            }
            body.push_str(&line);
            external |= w.entry.origin != Origin::Clean;
            history.keep(Some(w.entry.id.clone()), &w.entry.text);
            held += 1;
        }
        // A count alone tells the run nothing and would still make it private.
        if held == 0 {
            return None;
        }
        if held < due.len() {
            body.push_str(&format!(
                "{} more task entries left out.\n",
                due.len() - held
            ));
        }
        Some(if external {
            crate::agent::outside_recall(TASK_STEM, NAME, &body, false)
        } else {
            format!("{TASK_STEM}{body}")
        })
    }

    pub fn record(&self, taint: Taint, blocks: &[String]) -> Result<()> {
        if blocks.is_empty() {
            return Ok(());
        }
        let history = self.index.task.as_ref().expect("task history");
        let keys = std::mem::take(&mut *history.pending.lock().expect("task receipts"));
        self.session.append(&Record::Taint(taint))?;
        let blocks = blocks
            .iter()
            .map(|text| crate::session::Recalled {
                external: outside_block(text),
                text: text.clone(),
            })
            .collect();
        self.session.append(&Record::TaskRecall { keys, blocks })
    }
}

#[async_trait]
impl RecallHost for TaskRecall {
    fn reader(&self) -> &Agent {
        &self.reader
    }

    async fn due(&self, taint: Taint) -> Option<String> {
        if taint.untrusted && self.outside_due.swap(false, Ordering::Relaxed) {
            self.own(true, true, tokio::time::Instant::now() + RECALL_DEADLINE)
                .await
        } else {
            None
        }
    }

    fn checkpoint(&self, taint: Taint, blocks: &[Block]) -> Result<()> {
        let recalled: Vec<_> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Text { text } if !text.starts_with(FAILED_STEM) => Some(text.clone()),
                _ => None,
            })
            .collect();
        self.record(taint, &recalled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::spans::tests::{board_note, task_fixture};

    #[tokio::test]
    async fn an_entry_too_long_to_hand_over_neither_blocks_the_rest_nor_goes_as_a_count() {
        for with_short in [false, true] {
            let home = crate::testdir::TestDir::new("task-too-long");
            let (session, cx) = task_fixture(&home);
            let mut long = board_note("s1", "board", false, "Clue that is long ");
            long.records[0].entry.kind = Kind::Open;
            long.records[0].entry.text.push_str(&"x".repeat(OWN_BYTES));
            let mut passes = vec![long];
            if with_short {
                let mut short = board_note("s2", "board", false, "Clue that fits");
                short.records[0].entry.kind = Kind::Done;
                passes.push(short);
            }
            let kept = crate::work_notes::Kept { passes };
            let index = Spans::shared(
                dir_in(&home),
                home.join("sessions"),
                Embedder::new("http://127.0.0.1:1").unwrap(),
            );
            index.set_notes(Some(Arc::new(move || Ok(kept.current()))));
            let host = TaskRecall::new(index, &session, "board", &cx)
                .await
                .unwrap();
            let mut convo = Conversation::default();
            let blocks = host
                .opening(
                    &cx,
                    &mut convo,
                    None,
                    tokio::time::Instant::now() + RECALL_DEADLINE,
                )
                .await;
            assert_eq!(convo.taint.private, with_short);
            assert_eq!(blocks.len(), usize::from(with_short));
            for block in blocks {
                assert!(block.contains("Clue that fits"), "{block}");
                assert!(block.ends_with("1 more task entries left out.\n"));
            }
        }
    }

    #[tokio::test]
    async fn task_recall_bounds_whole_entries_by_count_and_bytes_in_priority_order() {
        for long in [false, true] {
            let home = crate::testdir::TestDir::new("task-bound");
            let (session, cx) = task_fixture(&home);
            let mut passes = Vec::new();
            for n in 0..10 {
                let mut pass = board_note(
                    &format!("s{n}"),
                    "board",
                    false,
                    &format!("Clue number {n}"),
                );
                let e = &mut pass.records[0].entry;
                e.created_at += chrono::Duration::days(n);
                e.kind = match n {
                    0 => Kind::Open,
                    1 => Kind::Decided,
                    2 => Kind::Done,
                    _ => Kind::Learned,
                };
                if long {
                    e.text.push_str(&"墨".repeat(500));
                }
                passes.push(pass);
            }
            passes.reverse();
            let kept = crate::work_notes::Kept { passes };
            let index = Spans::shared(
                dir_in(&home),
                home.join("sessions"),
                Embedder::new("http://127.0.0.1:1").unwrap(),
            );
            index.set_notes(Some(Arc::new(move || Ok(kept.current()))));
            let host = TaskRecall::new(index, &session, "board", &cx)
                .await
                .unwrap();
            let block = host
                .own(false, false, tokio::time::Instant::now() + RECALL_DEADLINE)
                .await
                .unwrap();
            let expected = if long { 2 } else { OWN_ENTRIES };
            assert!(block.len() <= OWN_BYTES, "{}", block.len());
            assert!(crate::agent::is_harness_voice(&block));
            assert_eq!(block.matches("Clue number").count(), expected);
            assert!(block.ends_with(&format!("{} more task entries left out.\n", 10 - expected)));
            assert!(block.find("number 1").unwrap() < block.find("number 0").unwrap());
            if !long {
                assert!(block.find("number 0").unwrap() < block.find("number 9").unwrap());
            }
        }
    }
}
