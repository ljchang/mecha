//! Count runs separately, then cut whole units. Only positions within a
//! unit take part in its draw (CONCEPT-POINT-DESIGN §3).

use super::read::Trace;
use super::*;
use crate::goal::GoalRef;
use crate::session::{call::Disposition, Record};
use std::ops::Range;

#[derive(Debug, Serialize)]
pub struct Version3 {
    pub contract_version: u8,
    pub measures: Option<Counts>,
    pub reading: Reading,
    pub new_units_with_point_per_month: Option<f64>,
    pub floor_groups_absent_reason: &'static str,
    pub draw_seed: u64,
}

impl Default for Version3 {
    fn default() -> Self {
        Self {
            contract_version: 3,
            measures: None,
            reading: Reading::Inconclusive,
            new_units_with_point_per_month: None,
            floor_groups_absent_reason: "Source grouping is not implemented in this build",
            draw_seed: 42,
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub excluded: Excluded,
    pub eligible: usize,
    pub lost_from_version1: usize,
    pub admitted_by_mtime: usize,
    pub recovered_from_v1_untimed: usize,
    pub all_runs_read: usize,
    pub sessions_with_drops: usize,
    pub dropped: Dropped,
    pub runs_read: usize,
    pub runs_per_session: BTreeMap<usize, usize>,
    pub points_per_run: BTreeMap<usize, usize>,
    pub all_points: Rate,
    pub points_in_runs_with_refusals: usize,
    pub received_delivery: usize,
    pub units: Option<Units>,
}

#[derive(Debug, Default, Serialize)]
pub struct Excluded {
    pub too_large: usize,
    pub torn: usize,
    pub kind_unknown: usize,
    pub no_outcome: usize,
    pub opening_without_outcome: usize,
    pub outcome_without_opening: usize,
    pub rewritten: usize,
    pub parked: usize,
    pub owed: usize,
    pub uncovered: usize,
    pub untimed: usize,
    pub live: usize,
    pub quiet_period: usize,
    pub grew_while_read: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Dropped {
    pub run_error: usize,
    pub unfinished: usize,
    pub parked: usize,
    pub uncovered: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Rate {
    pub points: usize,
    pub y1: usize,
    pub y0: usize,
    pub base_rate: Option<f64>,
}

impl Rate {
    fn add(&mut self, y: bool) {
        self.points += 1;
        self.y1 += usize::from(y);
        self.y0 += usize::from(!y);
        self.base_rate = Some(self.y1 as f64 / self.points as f64);
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Units {
    pub carry_rows_unread: usize,
    pub total: usize,
    pub with_point: usize,
    pub points_per_unit: BTreeMap<usize, usize>,
    pub triggers: usize,
    pub largest_trigger_units: Option<usize>,
    pub drawn: Rate,
    pub train: Split,
    pub validation: Split,
    pub test: Split,
}

#[derive(Debug, Default, Serialize)]
pub struct Split {
    pub units: usize,
    pub units_with_point: usize,
    pub floor_groups: Option<usize>,
    pub drawn: Rate,
}

#[derive(Default)]
pub(super) struct Walk {
    pub counts: Counts,
    rows: Vec<Row<Points>>,
}

struct Points {
    family: Option<String>,
    outcomes: Vec<bool>,
}

pub(super) enum Event {
    Message(usize),
    Outcome {
        end: usize,
        parked: bool,
        refusals: bool,
    },
    Error,
    Refused {
        batch: usize,
        ordinal: usize,
        id: String,
        name: String,
    },
}

impl Event {
    pub fn read(record: &Record, index: usize, meta: &SessionMeta) -> Option<Self> {
        Some(match record {
            Record::Message(m) if index == 0 || read::opens(m) => Self::Message(index),
            Record::Outcome(o) => Self::Outcome {
                end: index,
                parked: o.stop_cause == Some(StopCause::Parked),
                refusals: read::refusals(o),
            },
            Record::RunError { .. } => Self::Error,
            Record::Call { session_id, call }
                if *session_id == meta.id
                    && !call.harness
                    && matches!(
                        call.disposition,
                        Disposition::Blocked
                            | Disposition::Denied
                            | Disposition::MalformedInput
                            | Disposition::UnknownTool
                            | Disposition::StagingFailed
                            | Disposition::Staged
                    ) =>
            {
                Self::Refused {
                    batch: call.batch,
                    ordinal: call.ordinal,
                    id: call.tool_use_id.clone(),
                    name: call.name.clone(),
                }
            }
            _ => return None,
        })
    }
}

struct Run<'a> {
    messages: Range<usize>,
    gates: Gates<'a>,
    refusals: bool,
}

#[derive(Default)]
struct Gates<'a> {
    positions: BTreeSet<(usize, usize, &'a str, &'a str)>,
}

#[derive(Default)]
struct Runs<'a> {
    kept: Vec<Run<'a>>,
    dropped: Dropped,
}

// Reuse an id only at its recorded position. A unique id and name can
// stand alone since a harness batch can be absent from the messages.
impl<'a> Gates<'a> {
    fn bind(self, messages: &'a [crate::message::Message]) -> BTreeSet<(usize, usize)> {
        let mut refused = BTreeSet::new();
        if self.positions.is_empty() {
            return refused;
        }
        let mut by_id = BTreeMap::new();
        let mut batch = 0;
        for (index, message) in messages.iter().enumerate() {
            if message.role != crate::message::Role::Assistant {
                continue;
            }
            let uses = message.tool_uses();
            for (ordinal, &(id, name, _)) in uses.iter().enumerate() {
                let pos = (index, ordinal);
                if self.positions.contains(&(batch, ordinal, id, name)) {
                    refused.insert(pos);
                }
                by_id
                    .entry((id, name))
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(pos));
            }
            batch += usize::from(!uses.is_empty());
        }
        for (_, _, id, name) in self.positions {
            if let Some(Some(pos)) = by_id.get(&(id, name)) {
                refused.insert(*pos);
            }
        }
        refused
    }
}

fn split<'a>(trace: &'a Trace, e: &mut Excluded) -> Option<Runs<'a>> {
    let mut runs = Runs::default();
    let mut start = None;
    let mut error = false;
    let mut gates = Gates::default();
    for event in &trace.events {
        match event {
            Event::Message(i) => {
                let m = &trace.messages[*i];
                if !read::opens(m) || (*i != 0 && crate::agent::owner_text(m).is_empty()) {
                    if *i == 0 {
                        e.outcome_without_opening += 1;
                        return None;
                    }
                    continue;
                }
                if start.replace(*i).is_some() {
                    if !error {
                        e.opening_without_outcome += 1;
                        return None;
                    }
                    runs.dropped.run_error += 1;
                }
                error = false;
                gates = Gates::default();
            }
            Event::Error => error = true,
            Event::Refused {
                batch,
                ordinal,
                id,
                name,
            } => {
                gates.positions.insert((*batch, *ordinal, id, name));
            }
            Event::Outcome {
                end,
                parked,
                refusals,
            } => {
                let Some(first) = start.take() else {
                    e.outcome_without_opening += 1;
                    return None;
                };
                if *parked {
                    runs.dropped.parked += 1;
                } else {
                    runs.kept.push(Run {
                        messages: first..*end,
                        gates: std::mem::take(&mut gates),
                        refusals: *refusals,
                    });
                }
            }
        }
    }
    if start.is_some() {
        if error {
            runs.dropped.run_error += 1;
        } else {
            runs.dropped.unfinished += 1;
        }
    }
    Some(runs)
}

pub(super) struct Sample {
    row: Row<Points>,
    dropped: Dropped,
    sizes: Vec<usize>,
    flagged: usize,
}

impl Walk {
    pub fn prepare(
        &mut self,
        meta: &SessionMeta,
        t: &Trace,
        checks: &read::Checks,
    ) -> Option<Sample> {
        let e = &mut self.counts.excluded;
        let mut runs = split(t, e)?;
        if t.rewritten {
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
        // A checkpoint covers a prefix. Find its end without scanning
        // the whole timeline once per run in a long chat.
        let covered = runs
            .kept
            .partition_point(|run| t.timeline.covering(run.messages.end - 1).is_some());
        runs.dropped.uncovered = runs.kept.len() - covered;
        runs.kept.truncate(covered);
        if runs.kept.is_empty() {
            e.uncovered += 1;
            return None;
        }
        let Some(ended) = t.ended.or(checks.modified) else {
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
        let mut sizes = Vec::new();
        let mut flagged = 0;
        let mut outcomes = Vec::new();
        for run in runs.kept {
            let messages = &t.messages[run.messages];
            let before = outcomes.len();
            measure::boundaries(messages, &run.gates.bind(messages), &mut outcomes);
            let size = outcomes.len() - before;
            sizes.push(size);
            if run.refusals {
                flagged += size;
            }
        }
        let mut row = Row::new(
            meta,
            ended,
            t,
            Points {
                family: None,
                outcomes,
            },
        );
        if meta.kind == Some(SessionKind::Trigger) {
            row.prompt = None;
            if matches!(t.goal(), Some(GoalRef::Trigger(_))) {
                row.data.family = row.goal.take();
            }
        }
        Some(Sample {
            row,
            dropped: runs.dropped,
            sizes,
            flagged,
        })
    }

    pub fn record(&mut self, sample: Sample, untimed: bool) {
        let Sample {
            row,
            dropped,
            sizes,
            flagged,
        } = sample;
        let m = &mut self.counts;
        m.eligible += 1;
        m.admitted_by_mtime += usize::from(untimed);
        m.received_delivery += usize::from(row.delivery);
        if dropped.run_error + dropped.unfinished + dropped.parked + dropped.uncovered == 0 {
            m.all_runs_read += 1;
        } else {
            m.sessions_with_drops += 1;
        }
        m.dropped.run_error += dropped.run_error;
        m.dropped.unfinished += dropped.unfinished;
        m.dropped.parked += dropped.parked;
        m.dropped.uncovered += dropped.uncovered;
        m.runs_read += sizes.len();
        *m.runs_per_session.entry(sizes.len()).or_default() += 1;
        for n in sizes {
            *m.points_per_run.entry(n).or_default() += 1;
        }
        for &y in &row.data.outcomes {
            m.all_points.add(y);
        }
        m.points_in_runs_with_refusals += flagged;
        self.rows.push(row);
    }

    pub fn finish(
        mut self,
        old: &Measures,
        stores: &read::Stores<'_>,
        now: DateTime<Utc>,
        reading: Reading,
    ) -> Version3 {
        let mut report = Version3::default();
        // Both contracts take the same path until check 5.
        let e = &mut self.counts.excluded;
        e.too_large = old.excluded.too_large;
        e.torn = old.excluded.torn;
        e.kind_unknown = old.excluded.kind_unknown;
        e.no_outcome = old.excluded.no_outcome;
        if let Some((carries, unread)) = &stores.carries {
            let groups = measure::components(&self.rows, carries);
            let mut units = Units {
                total: groups.len(),
                carry_rows_unread: *unread,
                ..Default::default()
            };
            let mut families = BTreeMap::new();
            let seeds = crate::sample::SeedStream::new(report.draw_seed);
            let mut recent = 0;
            for (i, group) in groups.iter().enumerate() {
                let side = match measure::side_of_cut(i, groups.len()) {
                    measure::SideOfCut::Train => &mut units.train,
                    measure::SideOfCut::Validation => &mut units.validation,
                    measure::SideOfCut::Test => &mut units.test,
                };
                side.units += 1;
                for family in group
                    .iter()
                    .filter_map(|r| r.data.family.as_ref())
                    .collect::<BTreeSet<_>>()
                {
                    *families.entry(family).or_insert(0) += 1;
                }
                let size = group.iter().map(|r| r.data.outcomes.len()).sum();
                *units.points_per_unit.entry(size).or_default() += 1;
                let Some(position) = draw(size, seeds.next()) else {
                    continue;
                };
                let y = group
                    .iter()
                    .flat_map(|r| &r.data.outcomes)
                    .nth(position)
                    .unwrap();
                units.with_point += 1;
                side.units_with_point += 1;
                units.drawn.add(*y);
                side.drawn.add(*y);
                // Date new support at the first session with a point.
                // A later retry cannot make an old unit new again.
                if let Some(first) = group.iter().find(|r| !r.data.outcomes.is_empty()) {
                    recent += usize::from(measure::recent_month(now, first.ended));
                }
            }
            units.triggers = families.len();
            units.largest_trigger_units = families.into_values().max();
            // Both versions have the same torn rows, headers and stores.
            if reading != Reading::Inconclusive {
                if measure::enough(
                    units.train.units_with_point,
                    units.test.units_with_point,
                    units.test.drawn.y1,
                ) {
                    report.reading = Reading::EnoughToBuildTheMiner;
                } else {
                    report.reading = Reading::ThinRecordMoreFirst;
                    report.new_units_with_point_per_month = Some(recent as f64 / 3.);
                }
            }
            self.counts.units = Some(units);
        }
        report.measures = Some(self.counts);
        report
    }
}

fn draw(size: usize, seed: u64) -> Option<usize> {
    crate::sample::with_replacement(size, seed, 1).next()
}
