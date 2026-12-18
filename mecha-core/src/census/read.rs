//! Read one record at a time. Keep only join fields from the other stores,
//! so their drafts, questions and verdicts never ride along with a row.

use super::*;
use crate::closure::Entry;
use crate::message::{Block, Message, Role};
use crate::session::{Record, TaintTimeline};
use crate::surface::SurfaceStore;
use anyhow::{ensure, Result};
use serde::de::DeserializeOwned;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::Path;

// The memory recorders' bound (`memory_session::authority::SOURCE_MAX`).
// That module is behind a build feature, so the value is restated here.
const MAX: u64 = 32 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Index {
    pub ids: BTreeSet<String>,
    missing: usize,
}

impl Index {
    fn insert(&mut self, ids: Vec<String>) {
        if ids.iter().all(|id| id.trim().is_empty()) {
            self.missing += 1;
        }
        self.ids
            .extend(ids.into_iter().filter(|id| !id.trim().is_empty()));
    }
}

#[derive(Default)]
pub(super) struct Drafts {
    pub calls: BTreeMap<String, BTreeSet<String>>,
    missing: usize,
}

pub(super) struct Stores<'a> {
    paths: &'a Paths,
    strict_io: bool,
    pub surfaces: Option<SurfaceStore>,
    open: BTreeSet<String>,
    writing_at_start: BTreeSet<String>,
    pub carries: Option<(BTreeMap<String, Vec<String>>, usize)>,
    pub drafts: Option<Drafts>,
    pub verdicts: Option<Index>,
    pub closures: Option<Index>,
}

fn regular(path: &Path) -> Result<()> {
    ensure!(path.symlink_metadata()?.is_file());
    Ok(())
}

fn directory(path: &Path) -> Result<fs::ReadDir> {
    ensure!(path.symlink_metadata()?.is_dir());
    Ok(fs::read_dir(path)?)
}

/// A store nothing has written yet holds no rows: absent is empty, as
/// `RunMarkers::live_names` reads a missing marker directory. Only a path
/// that is there and cannot be read is unknown. Without this a home that
/// never parked a question could not be counted at all.
fn absent(path: &Path) -> bool {
    matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Whether one row that cannot be parsed fails the store or is passed over
/// and counted. A marker or a question may name any session, so one that
/// cannot be read is `Stop`. An audit trail's own readers skip a torn row
/// so that it cannot hide the rest; the census does the same and says how
/// many (`Skip`).
#[derive(Clone, Copy, PartialEq)]
enum Torn {
    Stop,
    Skip,
}

/// Returns how many rows were passed over. The directory itself, and a
/// file that is no regular file, fail the store under either rule.
fn files<T: DeserializeOwned>(
    dir: &Path,
    extension: &str,
    torn: Torn,
    mut visit: impl FnMut(T),
) -> Result<usize> {
    let mut skipped = 0;
    if absent(dir) {
        return Ok(skipped);
    }
    for entry in directory(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == extension) {
            // A marker cleared, a question answered or a draft released
            // while the walk was on names nothing any more. Only a file
            // that is there and cannot be read is a failure.
            let Some(file) = still_there(&path)? else {
                continue;
            };
            match serde_json::from_reader(BufReader::new(file)) {
                Ok(row) => visit(row),
                Err(_) if torn == Torn::Skip => skipped += 1,
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(skipped)
}

/// The file, or `None` when it went away between the listing and the open.
pub(super) fn still_there(path: &Path) -> Result<Option<File>> {
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    match path.symlink_metadata() {
        Err(e) if gone(&e) => return Ok(None),
        meta => ensure!(meta?.is_file()),
    }
    match File::open(path) {
        Err(e) if gone(&e) => Ok(None),
        file => Ok(Some(file?)),
    }
}

/// An append-only ledger, read as bytes: one invalid byte in an old torn
/// line must not hide the lines after it. Returns the lines passed over.
fn ledger<T: DeserializeOwned>(path: &Path, mut visit: impl FnMut(T)) -> Result<usize> {
    let mut skipped = 0;
    if absent(path) {
        return Ok(skipped);
    }
    regular(path)?;
    for line in fs::read(path)?.split(|&b| b == b'\n') {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice(line) {
            Ok(row) => visit(row),
            Err(_) => skipped += 1,
        }
    }
    Ok(skipped)
}

// live_writer_of sweeps stale markers. Checking the same pid and session
// read-only also lets us refuse an unreadable entry in either directory.
fn writers(dir: &Path) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    files(
        dir,
        "running",
        Torn::Stop,
        |marker: crate::runmarker::RunMarker| {
            if let Some(id) = marker.session.filter(|_| crate::process_alive(marker.pid)) {
                ids.insert(id);
            }
        },
    )?;
    Ok(ids)
}

fn question_ids(dir: &Path) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    files(dir, "json", Torn::Stop, |q: crate::questions::Question| {
        if q.is_open() {
            ids.insert(q.session_id);
        }
    })?;
    Ok(ids)
}

fn drafts(dir: &Path) -> Result<Drafts> {
    let mut index = Drafts::default();
    let skipped = files(
        dir,
        "json",
        Torn::Skip,
        |item: crate::outbox::OutboxItem| {
            if matches!(item.status.as_str(), "sent" | "rejected") {
                match (item.session_id, item.call_id) {
                    (Some(s), Some(c)) if !s.trim().is_empty() && !c.trim().is_empty() => {
                        index.calls.entry(s).or_default().insert(c);
                    }
                    _ => index.missing += 1,
                }
            }
        },
    )?;
    index.missing += skipped;
    Ok(index)
}

fn verdicts(root: &Path) -> Result<Index> {
    let mut index = Index::default();
    ensure!(absent(root) || root.symlink_metadata()?.is_dir());
    let skipped = ledger(
        &root.join("verdicts.jsonl"),
        |v: crate::expectation::Verdict| {
            index.insert(vec![v.session_id]);
        },
    )?;
    index.missing += skipped;
    Ok(index)
}

fn closures(path: &Path) -> Result<Index> {
    let mut transitions = BTreeMap::new();
    let mut aborted = BTreeSet::new();
    let skipped = ledger(path, |entry| match entry {
        Entry::Transition(t) => {
            transitions.insert(t.id, t.sessions);
        }
        Entry::Aborted { of, .. } => {
            aborted.insert(of);
        }
        _ => (),
    })?;
    let mut index = Index::default();
    index.missing += skipped;
    // As in ClosureStore::transitions_from, an aborted move never happened.
    for (id, sessions) in transitions {
        if !aborted.contains(&id) {
            index.insert(sessions);
        }
    }
    Ok(index)
}

/// The carry edges, and how many ledger rows could not be read. A row
/// passed over may have been an edge, so the count rides with the
/// independence figures it could have changed.
fn carries(path: &Path) -> Result<(BTreeMap<String, Vec<String>>, usize)> {
    let mut edges = BTreeMap::<_, Vec<_>>::new();
    let skipped = ledger(path, |r: crate::trigger::RunRecord| {
        if let (Some(id), Some(source)) = (r.session_id, r.carried_from) {
            edges.entry(id).or_default().push(source);
        }
    })?;
    Ok((edges, skipped))
}

impl<'a> Stores<'a> {
    pub fn load(paths: &'a Paths, unavailable: &mut BTreeSet<Store>) -> Option<Self> {
        // Never print a store error. Its path or its parse error can name a session.
        fn check<T>(bad: &mut BTreeSet<Store>, store: Store, result: Result<T>) -> Option<T> {
            result.map_err(|_| bad.insert(store)).ok()
        }
        let tasks = check(
            unavailable,
            Store::TaskMarkers,
            writers(&paths.task_markers),
        );
        let triggers = check(
            unavailable,
            Store::TriggerMarkers,
            writers(&paths.trigger_markers),
        );
        let open = check(
            unavailable,
            Store::Questions,
            question_ids(&paths.questions),
        );
        let stores = Self {
            paths,
            strict_io: false,
            // Absent is empty here too: no surface loads, so every session
            // is counted as one that could not be asked.
            surfaces: check(
                unavailable,
                Store::Surfaces,
                if absent(&paths.surfaces) {
                    Ok(())
                } else {
                    directory(&paths.surfaces).map(|_| ())
                },
            )
            .map(|_| SurfaceStore::read_only(&paths.surfaces)),
            carries: check(
                unavailable,
                Store::TriggerLedger,
                carries(&paths.trigger_ledger),
            ),
            drafts: check(unavailable, Store::Outbox, drafts(&paths.outbox)),
            verdicts: check(
                unavailable,
                Store::ExpectationVerdicts,
                verdicts(&paths.appraisals),
            ),
            closures: check(unavailable, Store::Closures, closures(&paths.closures)),
            open: open?,
            writing_at_start: tasks?.into_iter().chain(triggers?).collect(),
        };
        Some(stores)
    }

    // Read only stores used by eligibility, grouping and point selection.
    // A store error can contain an identifier, so discard its details.
    #[cfg(feature = "memory-prototype")]
    pub fn for_groups(paths: &'a Paths) -> Result<Self> {
        let load = || -> Result<Self> {
            Ok(Self {
                paths,
                strict_io: true,
                writing_at_start: writers(&paths.task_markers)?
                    .into_iter()
                    .chain(writers(&paths.trigger_markers)?)
                    .collect(),
                open: question_ids(&paths.questions)?,
                carries: Some(carries(&paths.trigger_ledger)?),
                surfaces: None,
                drafts: None,
                verdicts: None,
                closures: None,
            })
        };
        load().map_err(|_| anyhow::anyhow!("incomplete origin stores"))
    }

    pub fn measures(&self) -> Measures {
        let join = |missing| Join {
            sessions: 0,
            unjoinable_rows: missing,
        };
        let arrangements = || Arrangements {
            observed: self.surfaces.as_ref().map(|_| Observed::default()),
            ..Default::default()
        };
        Measures {
            shapes_known: self.surfaces.as_ref().map(|_| 0),
            server_tools_named: self.surfaces.as_ref().map(|_| 0),
            arrangements: arrangements(),
            clean_arrangements: arrangements(),
            outcomes: Outcomes {
                resolved_draft: self.drafts.as_ref().map(|d| join(d.missing)),
                expectation: self.verdicts.as_ref().map(|v| join(v.missing)),
                task_closure: self.closures.as_ref().map(|c| join(c.missing)),
                any: (self.drafts.is_some() && self.verdicts.is_some() && self.closures.is_some())
                    .then_some(0),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

type Listing = (Vec<(SessionMeta, PathBuf)>, usize);

pub(super) fn listing(paths: &Paths) -> Option<Listing> {
    let dir = &paths.sessions;
    // No sessions directory is a home that has run nothing: zero, not unknown.
    if absent(dir) {
        return Some((Vec::new(), 0));
    }
    // The ordinary listing follows links. Refuse a redirected input before
    // it can read a header or mark from a different store.
    for entry in directory(dir).ok()? {
        let path = entry.ok()?.path();
        if path.extension().is_some_and(|ext| ext == "jsonl")
            && !path.symlink_metadata().ok()?.is_file()
        {
            return None;
        }
    }
    if dir.join("marks").is_symlink() || crate::session::Marks::ledger(dir).is_symlink() {
        return None;
    }
    Session::list_counting(dir).ok()
}

fn strict(line: &str) -> Option<Record> {
    // Mirror memory_session::recording::records, including nested duplicates.
    // Going through text again preserves the writer's f32 spelling.
    let crate::mismatch::UniqueValue(raw) = serde_json::from_str(line).ok()?;
    let record: Record = serde_json::from_value(raw.clone()).ok()?;
    // Held to "nothing read was dropped" only where the census rebuilds
    // content: a lost field there could move a result to another batch.
    if !matches!(
        record,
        Record::Message(_) | Record::Extend { .. } | Record::LateResult { .. }
    ) {
        return Some(record);
    }
    let encoded: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&record).ok()?).ok()?;
    kept(&raw, &encoded).then_some(record)
}

/// Does everything on the line survive re-encoding? Two kinds of old row
/// lose nothing and are not torn. A key the line lacks and the type now
/// defaults: the row predates the field. And a key the line has, holding
/// nothing (`false`, `null`, an empty list, map or string), that the
/// encoder now leaves out: the row predates the field being skipped when
/// empty. Byte equality charged exactly those rows. The cost is that an
/// unknown key holding nothing passes too, and it carries nothing.
fn kept(raw: &serde_json::Value, encoded: &serde_json::Value) -> bool {
    use serde_json::Value;
    let empty = |v: &Value| match v {
        Value::Null | Value::Bool(false) => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    };
    match (raw, encoded) {
        (Value::Object(r), Value::Object(e)) => r.iter().all(|(k, v)| match e.get(k) {
            Some(other) => kept(v, other),
            None => empty(v),
        }),
        (Value::Array(r), Value::Array(e)) => {
            r.len() == e.len() && r.iter().zip(e).all(|(a, b)| kept(a, b))
        }
        _ => raw == encoded,
    }
}

/// Seam for design step 1. Version 1 has no per-call execution records.
/// A program trace and an outcome's totals cannot establish disposition.
fn has_call_record(version: u8, _record: &Record) -> bool {
    match version {
        1 => false,
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Trace {
    pub messages: Vec<Message>,
    pub hash: Option<String>,
    pub anchor: Option<Option<crate::goal::GoalRef>>,
    pub rules_goal: Option<crate::goal::GoalRef>,
    pub extended: bool,
    pub late_result: bool,
    pub late_failure: bool,
    pub program: bool,
    pub call_records: bool,
    pub compactions: bool,
    pub refusals: bool,
    pub stop: Option<StopCause>,
    pub prompt: Option<[u8; 32]>,
    outcomes: usize,
    pub ended: Option<DateTime<Utc>>,
    pub rewritten: bool,
    pending: bool,
    pub timeline: TaintTimeline,
    pub events: Vec<version3::Event>,
}

pub(super) fn refusals(o: &crate::session::RunStats) -> bool {
    o.tool_denied > 0 || o.malformed_tool_args > 0 || o.blocked_sends > 0
}

pub(super) fn opens(m: &Message) -> bool {
    m.role == Role::User
        && !m
            .content
            .iter()
            .any(|b| matches!(b, Block::ToolResult { .. }))
}

impl Trace {
    pub fn goal(&self) -> Option<&crate::goal::GoalRef> {
        self.anchor.as_ref().unwrap_or(&self.rules_goal).as_ref()
    }

    fn parse(text: &str, meta: &SessionMeta, split: bool) -> Option<Self> {
        use sha2::{Digest, Sha256};
        if !text.ends_with('\n') {
            return None;
        }
        let mut t = Self::default();
        let mut valid = true;
        let records = text.lines().enumerate().map_while(|(n, line)| {
            let Some(mut record) = strict(line) else {
                valid = false;
                return None;
            };
            if split {
                t.events
                    .extend(version3::Event::read(&record, t.messages.len(), meta));
            }
            t.call_records |= has_call_record(VERSION, &record);
            match &mut record {
                Record::Meta(header) => valid &= n == 0 && header.id == meta.id,
                Record::Outcome(o) => {
                    t.outcomes += 1;
                    t.ended = o.ended_at;
                    t.stop = o.stop_cause;
                    t.compactions = o.compactions > 0;
                    t.refusals = refusals(o);
                    t.pending = false;
                }
                Record::Message(m) => {
                    if t.messages.is_empty() {
                        // The owner's words only. The harness folds a date
                        // reference and a situation brief into this message,
                        // and hashing them would split one request per day.
                        // A harness-composed opening has no words to match
                        // on, and one shared empty key would join them all.
                        let text = crate::agent::owner_text(m)
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        t.prompt = (!text.is_empty()).then(|| Sha256::digest(text).into());
                    }
                    // The timeline needs the message position alone.
                    t.messages.push(std::mem::replace(m, Message::user("")));
                }
                Record::Rewrite { .. } | Record::GoalContextClear => t.rewritten = true,
                Record::Extend { index, blocks } => {
                    t.extended = true;
                    if index.checked_add(1).is_none() {
                        valid = false;
                        return None;
                    }
                    if *index + 1 == t.messages.len() {
                        t.messages[*index].content.append(blocks);
                    }
                }
                Record::LateResult {
                    index,
                    tool_use_id,
                    content,
                    is_error,
                    external,
                } => {
                    t.late_result = true;
                    if let Some(m) = t.messages.get_mut(*index) {
                        crate::agent::apply_late_at(m, tool_use_id, content, *is_error, *external);
                    }
                }
                Record::PendingNote { .. } => t.pending = true,
                Record::LateFailure { .. } => t.late_failure = true,
                Record::Program { .. } => t.program = true,
                Record::GoalAnchor { goal } => t.anchor = Some(goal.clone()),
                Record::Config(c) if t.outcomes == 0 => {
                    t.hash.clone_from(&c.tools_hash);
                    t.rules_goal = c.rules_goal.as_ref().and_then(|g| g.named()).cloned();
                }
                _ => (),
            }
            Some(record)
        });
        t.timeline = TaintTimeline::from_records(records);
        valid.then_some(t)
    }
}

fn reject(bucket: &mut usize) -> Result<Option<Row>, Store> {
    *bucket += 1;
    Ok(None)
}

pub(super) fn session(
    meta: &SessionMeta,
    path: &Path,
    now: DateTime<Utc>,
    stores: &Stores<'_>,
    measures: &mut Measures,
    mut walk: Option<&mut version3::Walk>,
) -> Result<Option<Row>, Store> {
    let e = &mut measures.excluded;
    let unreadable = |bucket: &mut usize| {
        if stores.strict_io {
            Err(Store::Sessions)
        } else {
            reject(bucket)
        }
    };
    let Ok(before) = path.symlink_metadata() else {
        return unreadable(&mut e.torn);
    };
    // A transcript the walk cannot read whole is unknown, not ineligible:
    // the keys that tie it to other sessions are in the part unread, so a
    // strict walk that dropped it could hand back one origin as two.
    if before.len() > MAX {
        return unreadable(&mut e.too_large);
    }
    let mut text = String::new();
    if !before.is_file()
        || File::open(path)
            .and_then(|f| f.take(MAX + 1).read_to_string(&mut text))
            .is_err()
    {
        return unreadable(&mut e.torn);
    }
    if text.len() as u64 > MAX {
        return unreadable(&mut e.too_large);
    }
    let Some(trace) = Trace::parse(&text, meta, walk.is_some()) else {
        return unreadable(&mut e.torn);
    };
    drop(text);
    if meta.kind.is_none() {
        return reject(&mut e.kind_unknown);
    }
    if trace.outcomes == 0 {
        return reject(&mut e.no_outcome);
    }
    let making = trace.messages.iter().flat_map(|m| &m.content).any(|b| {
        matches!(b, Block::ToolResult { content, .. } if content.starts_with(crate::imagegen::BEING_MADE))
    });
    let checks = Checks {
        now,
        modified: before.modified().ok().map(Into::into),
        parked: trace.stop == Some(StopCause::Parked) || stores.open.contains(&meta.id),
        owed: trace.pending || making,
        live: stores.writing_at_start.contains(&meta.id),
    };
    let untimed = e.untimed;
    let single = single(&trace, &checks, e);
    let runs = walk
        .as_deref_mut()
        .and_then(|w| w.prepare(meta, &trace, &checks));
    if single.is_none() && runs.is_none() {
        return Ok(None);
    }
    let sample = single.map(|(taint, ended)| {
        (
            measure::Sample::new(meta, ended, &trace, taint, stores),
            taint,
        )
    });
    // Confirm both candidates against the same writer and length checks.
    let tasks = writers(&stores.paths.task_markers).map_err(|_| Store::TaskMarkers)?;
    let triggers = writers(&stores.paths.trigger_markers).map_err(|_| Store::TriggerMarkers)?;
    if tasks.contains(&meta.id) || triggers.contains(&meta.id) {
        if let Some(w) = walk {
            w.counts.excluded.live += usize::from(runs.is_some());
        }
        e.live += usize::from(sample.is_some());
        return Ok(None);
    }
    if !path
        .symlink_metadata()
        .is_ok_and(|after| after.is_file() && after.len() == before.len())
    {
        if let Some(w) = walk {
            w.counts.excluded.grew_while_read += usize::from(runs.is_some());
        }
        return if sample.is_some() {
            unreadable(&mut e.grew_while_read)
        } else {
            Ok(None)
        };
    }
    if let Some(w) = walk {
        if let Some(runs) = runs {
            w.counts.recovered_from_v1_untimed += e.untimed - untimed;
            w.record(runs, trace.ended.is_none());
        } else {
            w.counts.lost_from_version1 += 1;
        }
    }
    Ok(sample.map(|(s, taint)| s.record(trace, taint, measures)))
}

pub(super) struct Checks {
    now: DateTime<Utc>,
    pub modified: Option<DateTime<Utc>>,
    pub parked: bool,
    pub owed: bool,
    pub live: bool,
}

impl Checks {
    pub fn recent(&self, ended: DateTime<Utc>) -> bool {
        self.now - ended < chrono::Duration::hours(24)
    }
}

fn single(trace: &Trace, checks: &Checks, e: &mut Exclusions) -> Option<(Taint, DateTime<Utc>)> {
    if trace.outcomes != 1
        || !trace.messages.first().is_some_and(opens)
        // A later opening is the owner speaking again. The harness's own
        // user-voice text after a turn with no calls opens nothing.
        || trace
            .messages
            .iter()
            .skip(1)
            .any(|m| opens(m) && !crate::agent::owner_text(m).is_empty())
    {
        e.several_runs += 1;
        return None;
    }
    if trace.rewritten {
        e.rewritten += 1;
        return None;
    }
    if checks.parked {
        e.parked += 1;
        return None;
    }
    if checks.owed {
        e.owed += 1;
        return None;
    }
    let Some(taint) = trace.timeline.covering(trace.messages.len() - 1) else {
        e.uncovered += 1;
        return None;
    };
    let Some(ended) = trace.ended else {
        e.untimed += 1;
        return None;
    };
    if checks.live {
        e.live += 1;
        return None;
    }
    if checks.recent(ended) {
        e.quiet_period += 1;
        return None;
    }
    Some((taint, ended))
}
