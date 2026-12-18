//! Versions 1 and 3 of the concept census. Only counts cross the report boundary.
//! Keys exist for the duration of the walk because a key on disk would be
//! another trace for session deletion to find.

use crate::agent::{StopCause, Taint};
use crate::runlog::Scan;
use crate::session::{Session, SessionKind, SessionMeta};
use crate::tool::concepts::Kind;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

mod measure;
mod read;
mod version3;
pub use version3::Version3;
#[cfg(test)]
mod tests;

const VERSION: u8 = 1;

pub struct Paths {
    pub sessions: PathBuf,
    pub surfaces: PathBuf,
    pub outbox: PathBuf,
    pub appraisals: PathBuf,
    pub closures: PathBuf,
    pub questions: PathBuf,
    pub trigger_ledger: PathBuf,
    pub task_markers: PathBuf,
    pub trigger_markers: PathBuf,
    pub experiment_home: bool,
}

impl Paths {
    pub fn defaults() -> anyhow::Result<Self> {
        let home = crate::work::mecha_home()?;
        let triggers = crate::trigger::TriggerStore::default_root()?;
        Ok(Self {
            sessions: Session::default_dir()?,
            surfaces: crate::surface::SurfaceStore::default_root()?,
            outbox: crate::outbox::OutboxStore::default_root()?,
            appraisals: crate::appraisal_store::AppraisalStore::default_root()?,
            closures: crate::closure::ClosureStore::default_root()?.join("closures.jsonl"),
            questions: crate::questions::QuestionStore::default_root()?,
            trigger_ledger: triggers.join("runs.jsonl"),
            task_markers: crate::runmarker::task_dir_under(&home),
            trigger_markers: crate::trigger::TriggerStore::locks_dir_at(&triggers),
            experiment_home: crate::experiment::is_experiment_home(&home),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Store {
    Sessions,
    Surfaces,
    Outbox,
    ExpectationVerdicts,
    Closures,
    Questions,
    TriggerLedger,
    TaskMarkers,
    TriggerMarkers,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    EnoughToBuildTheMiner,
    ThinRecordMoreFirst,
    #[serde(other)]
    Inconclusive,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub contract_version: u8,
    pub copied_no_content: bool,
    pub unavailable: BTreeSet<Store>,
    pub population: Option<Population>,
    pub measures: Option<Measures>,
    pub reading: Reading,
    pub new_clean_scoreable_per_month: Option<f64>,
    pub version3: Version3,
}

#[derive(Debug, Default, Serialize)]
pub struct Population {
    pub listed: usize,
    pub unreadable_headers: usize,
    pub hidden_test: usize,
    pub hidden_experiment: usize,
    pub hidden_driven: usize,
    pub admitted: usize,
    pub by_kind: Vec<KindCount>,
    pub kind_unrecorded: usize,
}

#[derive(Debug, Serialize)]
pub struct KindCount {
    pub kind: SessionKind,
    pub sessions: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Measures {
    pub excluded: Exclusions,
    pub eligible: usize,
    pub stop_causes: BTreeMap<StopCause, usize>,
    pub stop_unrecorded: usize,
    pub extended: usize,
    pub late_result: usize,
    pub late_failure: usize,
    pub program: usize,
    pub compactions_without_rewrite: usize,
    pub has_call_records: usize,
    pub effects_known: Option<usize>,
    pub surface_cited: usize,
    pub shapes_known: Option<usize>,
    /// Of those, surfaces naming at least one tool `server__tool`. Only
    /// these can be asked about arrangements: a server whose tools keep
    /// their raw names is invisible here, so the arrangement counts are a
    /// lower bound on what the live extractor would see.
    pub server_tools_named: Option<usize>,
    pub result_origin_recorded: usize,
    pub received_delivery: usize,
    pub calls: Calls,
    pub arrangements: Arrangements,
    pub clean_arrangements: Arrangements,
    pub predictions: Predictions,
    pub clean_predictions: Predictions,
    pub outcomes: Outcomes,
    pub clean: Support,
    pub untrusted: Support,
    pub independence_upper_bound: Option<Independence>,
}

#[derive(Debug, Default, Serialize)]
pub struct Exclusions {
    pub too_large: usize,
    pub torn: usize,
    pub kind_unknown: usize,
    pub no_outcome: usize,
    pub several_runs: usize,
    pub rewritten: usize,
    pub parked: usize,
    pub owed: usize,
    pub uncovered: usize,
    /// An outcome from before `RunStats::ended_at`. Apart from `live`:
    /// an old row with no end time is not a session being written.
    pub untimed: usize,
    /// A live run marker names the session.
    pub live: usize,
    /// Ended less than a day ago. Waiting fixes this; nothing is in flight.
    pub quiet_period: usize,
    /// The file changed length under the read: a concurrency fault.
    pub grew_while_read: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Calls {
    pub zero: usize,
    pub one_to_two: usize,
    pub three_to_nine: usize,
    pub ten_or_more: usize,
    pub zero_services: usize,
    pub one_service: usize,
    pub two_services: usize,
    pub three_or_more_services: usize,
    pub any_failed: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Arrangements {
    pub could_not_be_asked: usize,
    pub observed: Option<Observed>,
}

#[derive(Debug, Default, Serialize)]
pub struct Observed {
    pub bracket: usize,
    pub linked: usize,
    pub neither: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Predictions {
    pub with_point: usize,
    pub terminal: usize,
    pub unsettled_first: usize,
    pub several_failed_tools: usize,
    pub unsettled_next: usize,
    pub scoreable: usize,
    /// Scoreable points in runs whose outcome counts a harness refusal
    /// (denied, malformed arguments, a blocked send). Only the policy,
    /// hook and owner refusals carry a prefix the census can read; the
    /// interlock, the planning gate and the like write a plain failed
    /// result, so a point in such a run may be the harness refusing and
    /// not a tool failing. A caution on the base rate, not a correction.
    pub scoreable_in_runs_with_refusals: usize,
    pub retried: usize,
    pub succeeded: usize,
    pub base_rate: Option<f64>,
}

#[derive(Debug, Default, Serialize)]
pub struct Outcomes {
    pub ending: usize,
    pub planning: usize,
    pub resolved_draft: Option<Join>,
    pub expectation: Option<Join>,
    pub task_closure: Option<Join>,
    pub any: Option<usize>,
}

#[derive(Debug, Default, Serialize)]
pub struct Join {
    pub sessions: usize,
    pub unjoinable_rows: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Support {
    pub sessions: usize,
    pub private: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Independence {
    /// Trigger-ledger rows that could not be read. Each may have been a
    /// carry edge, so the groups below may be split finer than they are.
    pub carry_rows_unread: usize,
    pub origin_groups: Distribution,
    pub clean_predictions: Predictions,
    pub arrangements: Option<Keys>,
    pub clean_arrangements: Option<Keys>,
    pub train: Side,
    pub validation: Side,
    pub test: Side,
    pub clean_keys_on_train_and_test: Option<usize>,
}

#[derive(Debug, Default, Serialize)]
pub struct Keys {
    pub by_supporting_groups: Distribution,
    pub repeated_across_services: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Distribution {
    pub total: usize,
    pub one: usize,
    pub two: usize,
    pub three_to_five: usize,
    pub more_than_five: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Side {
    pub groups: usize,
    pub clean_scoreable: usize,
    pub succeeded: usize,
}

// Only the keys needed to compare two rows survive the transcript.
struct Row<T = Retry> {
    id: String,
    created: DateTime<Utc>,
    ended: DateTime<Utc>,
    goal: Option<String>,
    thread: Option<String>,
    prompt: Option<[u8; 32]>,
    delivery: bool,
    data: T,
}

struct Retry {
    clean: bool,
    point: Option<Point>,
    arrangement: Option<Arrangement>,
}

struct Arrangement {
    kind: Kind,
    key: String,
    services: BTreeSet<String>,
}

struct Point {
    unsettled_first: bool,
    several: bool,
    unsettled_next: bool,
    terminal: bool,
    retried: bool,
    succeeded: bool,
    /// The run's outcome counts a refusal by the harness.
    refused_run: bool,
}

impl Point {
    fn scoreable(&self) -> bool {
        !self.terminal && !self.several && !self.unsettled_next
    }
}

/// No partial eligibility result can survive an unreadable writer or
/// question store. A failed outcome join leaves the other measures intact.
pub fn count(paths: &Paths, now: DateTime<Utc>) -> Report {
    let mut report = Report {
        contract_version: VERSION,
        copied_no_content: true,
        unavailable: BTreeSet::new(),
        population: None,
        measures: None,
        reading: Reading::Inconclusive,
        new_clean_scoreable_per_month: None,
        version3: Version3::default(),
    };
    let stores = read::Stores::load(paths, &mut report.unavailable);
    let Some((mut listed, skipped)) = read::listing(paths) else {
        report.unavailable.insert(Store::Sessions);
        return report;
    };
    let scan = Scan::for_experiment_home(paths.experiment_home);
    let mut population = Population {
        listed: listed.len() + skipped,
        unreadable_headers: skipped,
        by_kind: SessionKind::ALL
            .into_iter()
            .map(|kind| KindCount { kind, sessions: 0 })
            .collect(),
        ..Default::default()
    };
    listed.retain(|(meta, _)| {
        if !scan.admits(meta) {
            population.hidden_test += usize::from(scan.hides_test(meta));
            population.hidden_experiment += usize::from(scan.hides_experiment(meta));
            population.hidden_driven += usize::from(scan.hides_driven(meta));
            return false;
        }
        population.admitted += 1;
        if let Some(bucket) = population
            .by_kind
            .iter_mut()
            .find(|b| Some(b.kind) == meta.kind)
        {
            bucket.sessions += 1;
        } else {
            population.kind_unrecorded += 1;
        }
        true
    });
    let total = population.listed;
    let admitted = population.admitted;
    report.population = Some(population);
    let Some(stores) = stores else { return report };
    let mut measures = stores.measures();
    let mut rows = Vec::new();
    let mut walk = version3::Walk::default();
    for (meta, path) in listed {
        match read::session(&meta, &path, now, &stores, &mut measures, Some(&mut walk)) {
            Ok(Some(row)) => rows.push(row),
            Ok(None) => (),
            Err(store) => {
                report.unavailable.insert(store);
                return report;
            }
        }
    }
    let (independence, recent) = measure::groups(rows, &stores, now);
    measures.independence_upper_bound = independence;
    report.reading = measure::reading(&measures, skipped, total, admitted);
    if report.reading == Reading::ThinRecordMoreFirst {
        report.new_clean_scoreable_per_month = Some(recent as f64 / 3.);
    }
    report.version3 = walk.finish(&measures, &stores, now, report.reading);
    report.measures = Some(measures);
    report
}

// Render the same closed fields in both views. A new count cannot silently
// disappear from the terminal report.
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use serde_json::Value;
        fn show(f: &mut fmt::Formatter<'_>, name: &str, v: &Value, depth: usize) -> fmt::Result {
            let label = name.replace('_', " ");
            let pad = "  ".repeat(depth);
            match v {
                Value::Object(fields) if !fields.is_empty() => {
                    writeln!(f, "{pad}{label}")?;
                    for (key, value) in fields {
                        show(f, key, value, depth + 1)?;
                    }
                    Ok(())
                }
                Value::Array(items) if name == "by_kind" => {
                    writeln!(f, "{pad}{label}")?;
                    for item in items {
                        show(
                            f,
                            item["kind"].as_str().ok_or(fmt::Error)?,
                            &item["sessions"],
                            depth + 1,
                        )?;
                    }
                    Ok(())
                }
                Value::Array(items) => writeln!(
                    f,
                    "{pad}{label}  {}",
                    if items.is_empty() {
                        "none".to_owned()
                    } else {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                ),
                Value::Object(_) => writeln!(f, "{pad}{label}  none"),
                Value::Null => writeln!(f, "{pad}{label}  unknown"),
                Value::String(s) => writeln!(f, "{pad}{label}  {}", s.replace('_', " ")),
                _ => writeln!(f, "{pad}{label}  {v}"),
            }
        }
        writeln!(
            f,
            "Concept census · contract version {} · copied no content",
            self.contract_version
        )?;
        let value = serde_json::to_value(self).map_err(|_| fmt::Error)?;
        // Every field but the two the header printed, in declaration
        // order, so a field added to `Report` reaches this view too.
        for (key, v) in value.as_object().ok_or(fmt::Error)? {
            if matches!(key.as_str(), "contract_version" | "copied_no_content")
                || (key == "new_clean_scoreable_per_month" && v.is_null())
            {
                continue;
            }
            show(f, key, v, 0)?;
        }
        writeln!(f, "Independence counts are upper bounds. Reworded requests and quoted results can hide shared origins.")
    }
}

// Only the manifest needs identifiers. Keep them out of Report and its wire format.
#[cfg(feature = "memory-prototype")]
#[allow(dead_code)] // The first producer is the miner.
pub(crate) mod origins {
    use super::*;
    use anyhow::{ensure, Result};

    pub(crate) struct OriginSession {
        pub id: String,
        pub created: DateTime<Utc>,
    }

    pub(crate) struct OriginGroup {
        pub sessions: Vec<OriginSession>,
        /// Index of the first scoreable session, independent of taint.
        pub point: Option<usize>,
    }

    /// Use the same admission and components as count. An unread carry, or
    /// an admitted transcript that is torn or too large to read, could put
    /// one origin on two sides, so a partial walk cannot make a cut. A
    /// session the census excludes after reading it whole is a different
    /// thing: it was read, and it is not in the population.
    pub(crate) fn origin_groups(paths: &Paths, now: DateTime<Utc>) -> Result<Vec<OriginGroup>> {
        let stores = read::Stores::for_groups(paths)?;
        let Some((listed, 0)) = read::listing(paths) else {
            anyhow::bail!("incomplete session listing");
        };
        let Some((carries, 0)) = &stores.carries else {
            anyhow::bail!("incomplete carry ledger");
        };
        let scan = Scan::for_experiment_home(paths.experiment_home);
        let mut measures = stores.measures();
        let mut rows = Vec::new();
        let mut ids = BTreeSet::new();
        for (meta, path) in listed {
            if !scan.admits(&meta) {
                continue;
            }
            ensure!(ids.insert(meta.id.clone()), "ambiguous session identity");
            if let Some(row) = read::session(&meta, &path, now, &stores, &mut measures, None)
                .map_err(|_| anyhow::anyhow!("incomplete session walk"))?
            {
                rows.push(row);
            }
        }
        Ok(measure::components(&rows, carries)
            .into_iter()
            .map(|group| OriginGroup {
                // Eval §1 also rules out missing earlier results. The v1
                // census counts those separately but can still score them.
                point: group.iter().position(|row| {
                    row.data
                        .point
                        .as_ref()
                        .is_some_and(|p| p.scoreable() && !p.unsettled_first)
                }),
                sessions: group
                    .into_iter()
                    .map(|row| OriginSession {
                        id: row.id.clone(),
                        created: row.created,
                    })
                    .collect(),
            })
            .collect())
    }
}
