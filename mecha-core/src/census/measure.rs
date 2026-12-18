//! Use result order for pairing and issue order for batch boundaries.
//! Concurrent calls can finish in a different order.

use super::read::{Stores, Trace};
use super::*;
use crate::goal::GoalRef;
use crate::message::{Block, Message, Role};
use crate::tool::{concepts::ToolShape, pattern};
use chrono::Datelike;

#[derive(Default)]
struct Batch<'a> {
    outstanding: usize,
    issued: BTreeSet<&'a str>,
    failed: BTreeSet<&'a str>,
    passed: BTreeSet<&'a str>,
}

fn point(batches: &[Batch<'_>]) -> Option<Point> {
    let at = batches
        .iter()
        .position(|b| b.outstanding == 0 && !b.failed.is_empty())?;
    let failed = &batches[at].failed;
    let next = batches.get(at + 1);
    let retry = next.filter(|_| failed.len() == 1);
    Some(Point {
        terminal: next.is_none(),
        unsettled_first: batches[..at].iter().any(|b| b.outstanding != 0),
        several: failed.len() > 1,
        // The retry was issued and its result never landed. Whether it
        // worked is unknown, and unknown is not a failure.
        unsettled_next: next.is_some_and(|b| b.outstanding != 0),
        retried: retry.is_some_and(|b| !failed.is_disjoint(&b.issued)),
        succeeded: retry.is_some_and(|b| !failed.is_disjoint(&b.passed)),
        refused_run: false,
    })
}

#[derive(Default)]
struct Traffic {
    finished: usize,
    services: usize,
    failed: bool,
    missing_origin: bool,
    draft: bool,
}

type Walked<'a> = (Traffic, Vec<Batch<'a>>, crate::tool::episodes::Refused);

pub(super) fn boundaries(
    messages: &[Message],
    gates: &BTreeSet<(usize, usize)>,
    out: &mut Vec<bool>,
) {
    let (_, batches, _) = calls(messages, None, gates);
    // The prefix is whole or there is no point (CONCEPT-POINT-DESIGN §3).
    // A call with no result leaves a hole in what a pattern is matched
    // against, so nothing from the first unsettled batch on is a point.
    let whole = batches
        .iter()
        .position(|b| b.outstanding != 0)
        .unwrap_or(batches.len());
    for pair in batches[..whole].windows(2) {
        let next = &pair[1];
        if !(next.failed.is_empty() && next.passed.is_empty()) {
            out.push(next.failed.is_empty());
        }
    }
}

fn calls<'a>(
    messages: &'a [Message],
    drafts: Option<&BTreeSet<String>>,
    gates: &BTreeSet<(usize, usize)>,
) -> Walked<'a> {
    let mut staged = crate::tool::episodes::Refused::new();
    let mut batches = Vec::<Batch>::new();
    let mut pending = BTreeMap::new();
    let mut services = BTreeSet::new();
    let mut matching = BTreeMap::new();
    let mut traffic = Traffic::default();
    // Calls the harness issued itself (a declared plan check). They are
    // its verification, never the run's work or its recovery.
    let mut own = BTreeMap::new();
    let mut memory = BTreeSet::new();
    for (index, m) in messages.iter().enumerate() {
        let mut ordinal = 0;
        let mut batch = None;
        for block in &m.content {
            let position = (index, ordinal);
            ordinal += usize::from(matches!(block, Block::ToolUse { .. }));
            match block {
                Block::ToolUse { id, name, input } if m.role == Role::Assistant && m.harness => {
                    own.insert(id, (name, input));
                }
                // The harness's memory, never an episode's subject: the
                // miner's extractor (`episodes::calls`) drops these names,
                // and the census must agree with it on what a call is.
                Block::ToolUse { id, name, .. }
                    if m.role == Role::Assistant
                        && crate::tool::episodes::MEMORY_TOOLS.contains(&name.as_str()) =>
                {
                    memory.insert(id);
                }
                Block::ToolUse { id, name, input } if m.role == Role::Assistant => {
                    let at = *batch.get_or_insert_with(|| {
                        batches.push(Batch::default());
                        batches.len() - 1
                    });
                    batches[at].issued.insert(name);
                    batches[at].outstanding += 1;
                    pending.insert(id, (at, name.as_str(), input, position));
                    if drafts.is_some_and(|ids| ids.contains(id)) {
                        *matching.entry(id).or_insert(0usize) += 1;
                    }
                }
                Block::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    if let Some((name, input)) = own.remove(tool_use_id) {
                        // Refused to the extractor too: no role binds to it.
                        staged.insert((name.clone(), input.to_string()));
                        continue;
                    }
                    if memory.remove(tool_use_id) {
                        continue;
                    }
                    traffic.missing_origin |= !m.tool_provenance.contains_key(tool_use_id);
                    let Some((at, name, input, position)) = pending.remove(tool_use_id) else {
                        continue;
                    };
                    let batch = &mut batches[at];
                    batch.outstanding -= 1;
                    if gates.contains(&position)
                        || content.starts_with("Blocked by")
                        || content.starts_with("Denied by the user")
                    {
                        continue;
                    }
                    if content.starts_with(crate::agent::STAGED_STEM) {
                        // Handed to the extractor as refused, so no
                        // arrangement role binds to a draft.
                        staged.insert((name.to_owned(), input.to_string()));
                        continue;
                    }
                    traffic.finished += 1;
                    services.insert(name.split_once("__").map(|(server, _)| server));
                    if *is_error {
                        traffic.failed = true;
                        batch.failed.insert(name);
                    } else {
                        batch.passed.insert(name);
                    }
                }
                _ => (),
            }
        }
    }
    traffic.services = services.len();
    // A provider can reuse an id. The outbox cannot locate one call then.
    traffic.draft = matching.values().any(|&n| n == 1);
    (traffic, batches, staged)
}

fn shapes(stores: &Stores<'_>, hash: Option<&str>) -> Option<Vec<ToolShape>> {
    let store = stores.surfaces.as_ref()?;
    let hash = hash?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let path = store.root().join(format!("{hash}.json"));
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let specs = store.load(hash)?;
    if crate::surface::fingerprint(&specs) != hash {
        return None;
    }
    Some(
        specs
            .iter()
            .filter(|s| s.name.contains("__"))
            .map(|s| ToolShape::of(&s.name, &s.description, &s.input_schema))
            .collect(),
    )
}

impl<T> Row<T> {
    pub(super) fn new(meta: &SessionMeta, ended: DateTime<Utc>, t: &Trace, data: T) -> Self {
        let goal = t
            .goal()
            .filter(|g| {
                matches!(
                    g,
                    GoalRef::Task(_) | GoalRef::Trigger(_) | GoalRef::Request(_)
                )
            })
            .map(ToString::to_string);
        let thread = match meta.kind {
            Some(SessionKind::Slack) => meta.title.clone(),
            // A mail title is the drafting verb and then the thread's
            // handle ("reply <handle>"). The handle is the thread: a reply
            // and a forward of one mail read the same thread.
            Some(SessionKind::Mail) => meta
                .title
                .as_deref()
                .and_then(|t| t.rsplit(' ').next())
                .filter(|handle| !handle.is_empty())
                .map(|handle| format!("mail {handle}")),
            _ => None,
        };
        let delivery = t.messages.iter().filter(|m| m.role == Role::User).any(|m| {
            m.content.iter().any(
                // A recall, or another session's message: either way another
                // session's content reached this one.
                |b| {
                    matches!(b, Block::Text { text } if crate::agent::is_recall_delivery(text)
                    || text.contains(crate::mailbox::DELIVERY_STEM))
                },
            )
        });
        Self {
            id: meta.id.clone(),
            created: meta.created_at,
            ended,
            goal,
            thread,
            prompt: t.prompt,
            delivery,
            data,
        }
    }
}

pub(super) struct Sample {
    row: Row,
    traffic: Traffic,
    shapes: bool,
    /// The surface names at least one tool as a server's (`server__tool`).
    /// A surface records no server flag, so a server whose tools keep
    /// their raw names cannot be told from the harness, and a run on
    /// such a surface was not asked about arrangements at all.
    askable: bool,
    verdict: bool,
    closure: bool,
    planning: bool,
}

impl Sample {
    pub fn new(
        meta: &SessionMeta,
        ended: DateTime<Utc>,
        t: &Trace,
        taint: Taint,
        stores: &Stores<'_>,
    ) -> Self {
        let drafts = stores.drafts.as_ref().and_then(|d| d.calls.get(&meta.id));
        let (traffic, batches, staged) = calls(&t.messages, drafts, &BTreeSet::new());
        let mut point = point(&batches);
        if let Some(p) = &mut point {
            p.refused_run = t.refusals;
        }
        let shapes = shapes(stores, t.hash.as_deref());
        let arrangement = shapes.as_ref().and_then(|shapes| {
            let p = pattern::extract(&meta.id, &t.messages, shapes, &staged)?;
            let services = [Some(&p.change), Some(&p.enabler), p.closer.as_ref()]
                .into_iter()
                .flatten()
                .filter_map(|s| s.name.split_once("__"))
                .map(|(server, _)| server.to_owned())
                .collect();
            Some(Arrangement {
                kind: p.kind,
                key: p.key(),
                services,
            })
        });
        let clean = crate::learning::classify_origin(Some(taint)) == crate::learning::Origin::Clean;
        Self {
            row: Row::new(
                meta,
                ended,
                t,
                Retry {
                    clean,
                    point,
                    arrangement,
                },
            ),
            traffic,
            shapes: shapes.is_some(),
            askable: shapes.as_ref().is_some_and(|s| !s.is_empty()),
            verdict: stores
                .verdicts
                .as_ref()
                .is_some_and(|v| v.ids.contains(&meta.id)),
            closure: stores
                .closures
                .as_ref()
                .is_some_and(|c| c.ids.contains(&meta.id)),
            planning: t.messages.iter().any(|m| m.planning.is_some()),
        }
    }

    pub fn record(self, t: Trace, taint: Taint, m: &mut Measures) -> Row {
        let row = self.row;
        m.eligible += 1;
        if let Some(cause) = t.stop {
            *m.stop_causes.entry(cause).or_default() += 1;
        } else {
            m.stop_unrecorded += 1;
        }
        m.extended += usize::from(t.extended);
        m.late_result += usize::from(t.late_result);
        m.late_failure += usize::from(t.late_failure);
        m.program += usize::from(t.program);
        m.compactions_without_rewrite += usize::from(t.compactions);
        m.has_call_records += usize::from(t.call_records);
        m.surface_cited += usize::from(t.hash.is_some());
        if let Some(n) = &mut m.shapes_known {
            *n += usize::from(self.shapes);
        }
        if let Some(n) = &mut m.server_tools_named {
            *n += usize::from(self.askable);
        }
        m.result_origin_recorded += usize::from(!self.traffic.missing_origin);
        m.received_delivery += usize::from(row.delivery);
        let support = if row.data.clean {
            &mut m.clean
        } else {
            &mut m.untrusted
        };
        support.sessions += 1;
        support.private += usize::from(taint.private);
        let calls = &mut m.calls;
        match self.traffic.finished {
            0 => calls.zero += 1,
            1..=2 => calls.one_to_two += 1,
            3..=9 => calls.three_to_nine += 1,
            _ => calls.ten_or_more += 1,
        }
        match self.traffic.services {
            0 => calls.zero_services += 1,
            1 => calls.one_service += 1,
            2 => calls.two_services += 1,
            _ => calls.three_or_more_services += 1,
        }
        calls.any_failed += usize::from(self.traffic.failed);
        m.predictions.add(row.data.point.as_ref());
        m.arrangements
            .add(self.askable, row.data.arrangement.as_ref());
        if row.data.clean {
            m.clean_predictions.add(row.data.point.as_ref());
            m.clean_arrangements
                .add(self.askable, row.data.arrangement.as_ref());
        }
        let o = &mut m.outcomes;
        o.ending += usize::from(t.stop.is_some());
        o.planning += usize::from(self.planning);
        for (join, matched) in [
            (&mut o.resolved_draft, self.traffic.draft),
            (&mut o.expectation, self.verdict),
            (&mut o.task_closure, self.closure),
        ] {
            if let Some(j) = join {
                j.sessions += usize::from(matched);
            }
        }
        if let Some(any) = &mut o.any {
            *any += usize::from(
                t.stop.is_some()
                    || self.planning
                    || self.traffic.draft
                    || self.verdict
                    || self.closure,
            );
        }
        row
    }
}

impl Arrangements {
    fn add(&mut self, shapes: bool, hit: Option<&Arrangement>) {
        if !shapes {
            self.could_not_be_asked += 1;
        } else if let Some(counts) = &mut self.observed {
            match hit.map(|a| a.kind) {
                Some(Kind::Bracket) => counts.bracket += 1,
                Some(Kind::Linked) => counts.linked += 1,
                Some(Kind::Unknown) => self.could_not_be_asked += 1,
                None => counts.neither += 1,
            }
        }
    }
}

impl Predictions {
    fn add(&mut self, p: Option<&Point>) {
        let Some(p) = p else { return };
        self.with_point += 1;
        self.terminal += usize::from(p.terminal);
        self.unsettled_first += usize::from(p.unsettled_first);
        self.several_failed_tools += usize::from(p.several);
        self.unsettled_next += usize::from(p.unsettled_next);
        if p.scoreable() {
            self.scoreable += 1;
            self.scoreable_in_runs_with_refusals += usize::from(p.refused_run);
            self.retried += usize::from(p.retried);
            self.succeeded += usize::from(p.succeeded);
            self.base_rate = Some(self.succeeded as f64 / self.scoreable as f64);
        }
    }
}

impl Distribution {
    fn add(&mut self, size: usize) {
        self.total += 1;
        match size {
            1 => self.one += 1,
            2 => self.two += 1,
            3..=5 => self.three_to_five += 1,
            _ => self.more_than_five += 1,
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum OriginKey<'a> {
    Goal(&'a str),
    Session(&'a str),
    Thread(&'a str),
    Prompt(&'a [u8; 32]),
}

// A delivery can connect two otherwise separate origins. Keep the edge
// but remove the recipient before choosing representatives or cutting.
pub(super) fn components<'a, T>(
    rows: &'a [Row<T>],
    carries: &'a BTreeMap<String, Vec<String>>,
) -> Vec<Vec<&'a Row<T>>> {
    let mut first = BTreeMap::new();
    let mut links = vec![Vec::new(); rows.len()];
    for (i, row) in rows.iter().enumerate() {
        let mut link = |key| {
            if let Some(j) = first.insert(key, i) {
                links[i].push(j);
                links[j].push(i);
            }
        };
        if let Some(p) = &row.prompt {
            link(OriginKey::Prompt(p));
        }
        link(OriginKey::Session(&row.id));
        for source in carries.get(&row.id).into_iter().flatten() {
            link(OriginKey::Session(source));
        }
        if let Some(g) = &row.goal {
            link(OriginKey::Goal(g));
        }
        if let Some(t) = &row.thread {
            link(OriginKey::Thread(t));
        }
    }
    let mut seen = vec![false; rows.len()];
    let mut groups = Vec::new();
    for i in 0..rows.len() {
        if seen[i] {
            continue;
        }
        let mut stack = vec![i];
        let mut group = Vec::new();
        while let Some(j) = stack.pop() {
            if std::mem::replace(&mut seen[j], true) {
                continue;
            }
            stack.extend(&links[j]);
            if !rows[j].delivery {
                group.push(&rows[j]);
            }
        }
        if !group.is_empty() {
            group.sort_by_key(|r| (r.created, &r.id));
            groups.push(group);
        }
    }
    // By each group's latest session: a trigger that has fired for months
    // is one group, and ordered by its first firing it would put sessions
    // newer than the whole test side into training.
    groups.sort_by_key(|g| g.last().map(|r| (r.created, &r.id)));
    groups
}

fn keys(groups: &[Vec<&Row>], clean_only: bool) -> Keys {
    // Union only the services playing roles for this key in this group.
    // One unrelated call must not turn a repeat into a cross-service hit.
    let mut support = BTreeMap::<_, BTreeMap<usize, BTreeSet<&str>>>::new();
    for (i, group) in groups.iter().enumerate() {
        for a in group
            .iter()
            .filter(|r| !clean_only || r.data.clean)
            .filter_map(|r| r.data.arrangement.as_ref())
        {
            support
                .entry(&a.key)
                .or_default()
                .entry(i)
                .or_default()
                .extend(a.services.iter().map(String::as_str));
        }
    }
    let mut out = Keys::default();
    for groups in support.values() {
        out.by_supporting_groups.add(groups.len());
        if !groups.values().all(|s| Some(s) == groups.values().next()) {
            out.repeated_across_services += 1;
        }
    }
    out
}

pub(super) enum SideOfCut {
    Train,
    Validation,
    Test,
}

pub(super) fn side_of_cut(i: usize, total: usize) -> SideOfCut {
    if i < total * 3 / 5 {
        SideOfCut::Train
    } else if i < total * 4 / 5 {
        SideOfCut::Validation
    } else {
        SideOfCut::Test
    }
}

pub(super) fn groups(
    rows: Vec<Row>,
    stores: &Stores<'_>,
    now: DateTime<Utc>,
) -> (Option<Independence>, usize) {
    let Some((carries, unread)) = &stores.carries else {
        return (None, 0);
    };
    let groups = components(&rows, carries);
    let mut out = Independence {
        carry_rows_unread: *unread,
        ..Default::default()
    };
    let mut train = BTreeSet::new();
    let mut test = BTreeSet::new();
    let mut recent = 0;
    for (i, group) in groups.iter().enumerate() {
        out.origin_groups.add(group.len());
        let (side, keys) = match side_of_cut(i, groups.len()) {
            SideOfCut::Train => (&mut out.train, Some(&mut train)),
            SideOfCut::Validation => (&mut out.validation, None),
            SideOfCut::Test => (&mut out.test, Some(&mut test)),
        };
        side.groups += 1;
        if let Some(keys) = keys {
            keys.extend(
                group
                    .iter()
                    .filter(|r| r.data.clean)
                    .filter_map(|r| r.data.arrangement.as_ref().map(|a| &a.key)),
            );
        }
        // One point per origin: the earliest clean session whose point can
        // be scored, else the earliest that has one. Chosen on there being
        // a next batch to read, never on how the retry went.
        let Some(first) = group
            .iter()
            .find(|r| r.data.clean && r.data.point.as_ref().is_some_and(Point::scoreable))
            .or_else(|| {
                group
                    .iter()
                    .find(|r| r.data.clean && r.data.point.is_some())
            })
        else {
            continue;
        };
        out.clean_predictions.add(first.data.point.as_ref());
        if let Some(point) = first.data.point.as_ref().filter(|p| p.scoreable()) {
            side.clean_scoreable += 1;
            side.succeeded += usize::from(point.succeeded);
            recent += usize::from(recent_month(now, first.ended));
        }
    }
    if stores.surfaces.is_some() {
        out.arrangements = Some(keys(&groups, false));
        out.clean_arrangements = Some(keys(&groups, true));
        out.clean_keys_on_train_and_test = Some(train.intersection(&test).count());
    }
    (Some(out), recent)
}

pub(super) fn recent_month(now: DateTime<Utc>, ended: DateTime<Utc>) -> bool {
    let months = (now.year() - ended.year()) * 12 + now.month() as i32 - ended.month() as i32;
    (1..=3).contains(&months)
}

pub(super) fn enough(train: usize, test: usize, successes: usize) -> bool {
    train >= 90 && test >= 30 && successes >= 5 && test.saturating_sub(successes) >= 5
}

/// `skipped` of `total` files found had no readable header. Tornness is
/// only asked of admitted sessions, so it has its own denominator.
pub(super) fn reading(m: &Measures, skipped: usize, total: usize, admitted: usize) -> Reading {
    let Some(support) = &m.independence_upper_bound else {
        return Reading::Inconclusive;
    };
    let test = &support.test;
    if skipped > total / 10 || m.excluded.torn > admitted / 10 || m.outcomes.any.is_none() {
        Reading::Inconclusive
    } else if enough(
        support.train.clean_scoreable,
        test.clean_scoreable,
        test.succeeded,
    ) {
        Reading::EnoughToBuildTheMiner
    } else {
        Reading::ThinRecordMoreFirst
    }
}
