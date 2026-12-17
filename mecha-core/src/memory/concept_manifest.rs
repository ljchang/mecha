//! CONCEPT-EVAL-DESIGN §2. Decide a side once per origin. Each session
//! keeps its own copy so forgetting a relative cannot move the survivors.

use super::{
    concept_graph::{source, write::*, MANIFEST_LOCATOR as LOCATOR},
    sql, task, Memory,
};
use crate::census::origins::OriginGroup;
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

// Earlier means more read. Unknown has no rank and cannot enter a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Assignment {
    Train,
    Validation,
    Shadow,
    Test,
    Held,
    #[serde(other)]
    Unknown,
}

use Assignment::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Row {
    pub assignment: Assignment,
    pub generation: u64,
    pub ordinal: usize,
}

pub(crate) enum Change<'a> {
    First(&'a [OriginGroup]),
    Deal {
        group: &'a OriginGroup,
        first_seen: &'a str,
    },
    // Supply both groups as they stood before the bridge. The merged
    // census has only one point and cannot say which test point was lost.
    Join {
        left: &'a OriginGroup,
        right: &'a OriginGroup,
        bridge: Option<&'a str>,
    },
    Next {
        groups: &'a [OriginGroup],
    },
}

pub(crate) enum Impact<'a> {
    None,
    Dropped(Vec<&'a str>),
    JoinedAfterScoring { points: Vec<&'a str> },
}

type Rows<'a> = Vec<(&'a str, Row)>;

fn members(group: &OriginGroup) -> impl Iterator<Item = &str> {
    group.sessions.iter().map(|s| s.id.as_str())
}

// A group as the cut sees it: its members that still have a source. A
// forgotten session stays in the census's listing (its transcript is the
// session store's to remove), but it is on no side and takes no row.
struct Ranked<'a> {
    members: Vec<&'a str>,
    latest: Option<chrono::DateTime<chrono::Utc>>,
    digest: String,
    used: bool,
}

// Both cuts take the caller's digests. Order the used groups first on
// later cuts so only the unread groups participate in the split.
fn cut(generation: u64, mut groups: Vec<Ranked<'_>>) -> Rows<'_> {
    groups.sort_by(|a, b| {
        let key = |g: &Ranked<'_>| (!g.used, g.latest);
        key(a).cmp(&key(b)).then_with(|| a.digest.cmp(&b.digest))
    });
    let n = groups.len();
    let (train, validation_end) = if generation == 1 {
        (n * 3 / 5, n * 4 / 5)
    } else {
        let train = groups.iter().take_while(|g| g.used).count();
        // Give validation the odd unread group. Test never gets the larger half.
        (train, n - (n - train) / 2)
    };
    let mut rows = Vec::new();
    for (ordinal, g) in groups.into_iter().enumerate() {
        let assignment = if ordinal < train {
            Train
        } else if ordinal < validation_end {
            Validation
        } else {
            Test
        };
        let row = Row {
            assignment,
            generation,
            ordinal,
        };
        rows.extend(g.members.into_iter().map(|id| (id, row)));
    }
    rows
}

fn deal(generation: u64, ordinal: usize, digest: &str) -> Result<Row> {
    // source_digest is hexadecimal. Use the low bit of the value, since
    // the ASCII spelling has the opposite parity for a through f.
    let bit = digest
        .chars()
        .next_back()
        .and_then(|c| c.to_digit(16))
        .context("missing source digest")?
        & 1;
    Ok(Row {
        assignment: if bit == 0 { Held } else { Shadow },
        generation,
        ordinal,
    })
}

fn precedence(left: Row, right: Row) -> [Row; 2] {
    let mut rows = [left, right];
    rows.sort_by_key(|r| (r.assignment, r.ordinal));
    rows
}

fn join<'a>(
    left: (&'a OriginGroup, Row),
    right: (&'a OriginGroup, Row),
    bridge: Option<&'a str>,
    scored: bool,
) -> Result<(Rows<'a>, Impact<'a>)> {
    let groups = [left, right];
    let [winner, _] = precedence(left.1, right.1);
    let mut rows = Vec::new();
    let mut points = Vec::new();
    let mut lost_test = false;
    for (group, old) in groups {
        ensure!(
            old.assignment != Unknown && old.generation == winner.generation,
            "incompatible manifest groups"
        );
        // A test group stops being a held-out point of its own when it
        // leaves the test side, and also when a scored generation counted
        // it beside the test group it now turns out to belong to: the score
        // holds two points for one origin, and the caller must be told.
        let merged = scored && old.assignment == Test && old != winner;
        if old.assignment == Test && (winner.assignment != Test || merged) {
            lost_test = true;
            if let Some(i) = group.point {
                points.push(group.sessions.get(i).context("invalid point")?.id.as_str());
            }
        }
        if old != winner && !(scored && old.assignment == Test) {
            rows.extend(members(group).map(|id| (id, winner)));
        }
    }
    if let Some(id) = bridge {
        rows.push((id, winner));
    }
    let impact = if !lost_test {
        Impact::None
    } else if scored {
        Impact::JoinedAfterScoring { points }
    } else {
        Impact::Dropped(points)
    };
    Ok((rows, impact))
}

struct Record {
    id: String,
    row: Row,
}

// Use the source already on the graph record. The payload and evidence
// carry neither a raw session id nor another digest of that id.
fn digest(instance: &str, session: &str) -> Result<String> {
    sql::source_digest(instance, &source(session))
}

type Index = BTreeMap<String, Record>;

// The rows this module owns. `Artifact::Manifest` is a shared kind, and
// another producer's record of it must not be read as a row or wedge a cut.
fn load(conn: &Connection, generation: u64, only: Option<&str>) -> Result<Index> {
    let mut query = conn.prepare(
        "SELECT id,source,json_extract(body,'$.artifact.data'),inputs,
                EXISTS(SELECT 1 FROM suppression WHERE digest=source)
         FROM graph_record WHERE (?1 IS NULL OR source=?1)
         AND json_extract(body,'$.artifact.kind')='manifest'
         AND json_extract(evidence,'$.locator')=?2",
    )?;
    let mut records = query.query(rusqlite::params![only, LOCATOR])?;
    let mut index = Index::new();
    while let Some(record) = records.next()? {
        let suppressed: bool = record.get(4)?;
        if suppressed && only.is_some() {
            continue;
        }
        let data: String = record.get(2)?;
        let row: Row =
            serde_json::from_str(&data).map_err(|_| anyhow::anyhow!("invalid manifest data"))?;
        if only.is_none() {
            ensure!(
                row.generation <= generation,
                "generation already superseded"
            );
        }
        if row.generation != generation {
            continue;
        }
        ensure!(
            !suppressed && record.get::<_, i64>(3)? == 0,
            "unavailable manifest source"
        );
        let stored = Record {
            id: record.get(0)?,
            row,
        };
        ensure!(
            index.insert(record.get(1)?, stored).is_none(),
            "duplicate manifest row"
        );
    }
    Ok(index)
}

// A graph record is immutable. Delete the old revision and everything
// computed over it before inserting the replacement. Deleting just the
// revision would cascade away links while leaving their outputs readable.
fn erase(tx: &Transaction<'_>, id: &str) -> Result<()> {
    tx.execute(
        "WITH RECURSIVE erased(id) AS (
           SELECT ?1 UNION SELECT output FROM graph_input JOIN erased ON input=erased.id
         ) DELETE FROM graph_record WHERE id IN (SELECT id FROM erased)",
        [id],
    )?;
    tx.execute(
        "DELETE FROM graph_node WHERE NOT EXISTS
         (SELECT 1 FROM graph_record WHERE node=graph_node.id)",
        [],
    )?;
    Ok(())
}

fn insert(tx: &Transaction<'_>, instance: &str, session: &str, row: Row) -> Result<()> {
    ensure!(row.assignment != Unknown, "unknown manifest assignment");
    artifact(
        tx,
        instance,
        session,
        &[],
        Artifact::Manifest,
        LOCATOR,
        &row,
    )?;
    Ok(())
}

fn evidence(locator: &str, data: &str) -> Evidence {
    Evidence {
        locator: locator.into(),
        digest: Sha256::digest(data.as_bytes()).into(),
        channel: Channel::Derived,
        corroboration: Corroboration::Unverified,
        completeness: Completeness::Full,
        occurred_at: None,
        scopes: BTreeSet::new(),
    }
}

fn artifact(
    tx: &Transaction<'_>,
    instance: &str,
    session: &str,
    consulted: &[GraphRef],
    kind: Artifact,
    locator: &str,
    payload: &impl Serialize,
) -> Result<GraphRef> {
    let data = serde_json::to_string(payload)?;
    let projection = Projection {
        session,
        evidence: evidence(locator, &data),
        consulted,
        revisions: &[],
    };
    Memory::insert_artifact(tx, instance, projection, kind, data)
}

struct Snapshot<'a> {
    instance: &'a str,
    index: Index,
    /// Source digests of forgotten sessions.
    forgotten: BTreeSet<String>,
}

fn forgotten(conn: &Connection) -> Result<BTreeSet<String>> {
    let mut query = conn.prepare("SELECT digest FROM suppression")?;
    let digests = query.query_map([], |r| r.get(0))?;
    Ok(digests.collect::<rusqlite::Result<_>>()?)
}

impl Snapshot<'_> {
    fn lookup(&self, id: &str) -> Result<Option<Row>> {
        let key = digest(self.instance, id)?;
        let row = self.index.get(&key).map(|record| record.row);
        ensure!(
            row.is_none_or(|r| r.assignment != Unknown),
            "unknown manifest assignment"
        );
        Ok(row)
    }

    // The census keeps listing a forgotten session. It is on no side
    // (§2: its group stays where it was with what is left), so every plan
    // leaves it out, and none may write a row back for it.
    fn live<'a>(&self, group: &'a OriginGroup) -> Result<Vec<&'a str>> {
        let mut live = Vec::new();
        for id in members(group) {
            if !self.forgotten.contains(&digest(self.instance, id)?) {
                live.push(id);
            }
        }
        Ok(live)
    }

    // The one row a group stands on. A join after scoring leaves the
    // scored test rows as they were (§2), so such a group holds its own
    // row and frozen test rows beside it: the group is on the more-read
    // side, and the frozen rows are history. Before scoring, two rows
    // in one group mean a join that was never made, and that is refused.
    fn standing(&self, live: &[&str], scored: bool) -> Result<Option<Row>> {
        let mut rows = Vec::new();
        for id in live {
            rows.extend(self.lookup(id)?);
        }
        let Some(&row) = rows.iter().min_by_key(|r| (r.assignment, r.ordinal)) else {
            return Ok(None);
        };
        ensure!(
            rows.iter()
                .all(|&r| r == row || (scored && r.assignment == Test)),
            "join required"
        );
        Ok(Some(row))
    }

    fn complete(&self, group: &OriginGroup, scored: bool) -> Result<Row> {
        let live = self.live(group)?;
        let row = self
            .standing(&live, scored)?
            .context("missing manifest row")?;
        let mut seen = BTreeSet::new();
        for id in live {
            self.lookup(id)?.context("missing manifest row")?;
            ensure!(seen.insert(id), "inconsistent origin");
        }
        Ok(row)
    }

    // Rows of the groups' ordinals whose session the census no longer
    // lists and nobody forgot: a session resumed after the cut holds two
    // runs, is no longer in the population, and keeps its row. Demanding
    // a listed session for every row refused every later join of its
    // group for good. When the group moves, such a row cannot be rewritten
    // (only its digest is known), so it is erased: its session is on no
    // side, which is what a session outside the population is. A scored
    // test row is history and stays.
    fn strays(&self, groups: [&OriginGroup; 2], scored: bool) -> Result<Vec<String>> {
        let mut listed = BTreeSet::new();
        let mut ordinals = BTreeSet::new();
        for group in groups {
            for id in self.live(group)? {
                let key = digest(self.instance, id)?;
                ordinals.extend(self.index.get(&key).map(|r| r.row.ordinal));
                listed.insert(key);
            }
        }
        Ok(self
            .index
            .iter()
            .filter(|(key, r)| {
                ordinals.contains(&r.row.ordinal)
                    && !listed.contains(*key)
                    && !(scored && r.row.assignment == Test)
            })
            .map(|(_, r)| r.id.clone())
            .collect())
    }

    fn plan_cut<'a>(
        &self,
        generation: u64,
        groups: &'a [OriginGroup],
        scored: bool,
    ) -> Result<Rows<'a>> {
        let mut ranked = Vec::new();
        let mut seen = BTreeSet::new();
        let mut ordinals = BTreeMap::new();
        for (i, group) in groups.iter().enumerate() {
            ensure!(!group.sessions.is_empty(), "empty origin");
            let live = self.live(group)?;
            // A group with nothing left is gone, and takes no ordinal.
            let Some(&first) = live.first() else {
                continue;
            };
            let mut used = false;
            for &id in &live {
                ensure!(seen.insert(id), "duplicate session in cut");
                if generation > 1 {
                    let row = self.lookup(id)?.context("undealt origin")?;
                    // A scored join can leave several ordinals in one
                    // component. Never let one ordinal split across sides.
                    ensure!(
                        *ordinals.entry(row.ordinal).or_insert(i) == i,
                        "split origin"
                    );
                    // Only scoring spends test outcomes. Train, validation
                    // and shadow may have been read before retirement (§2).
                    used |= match row.assignment {
                        Held => false,
                        Test => scored,
                        _ => true,
                    };
                }
            }
            let latest = group
                .sessions
                .iter()
                .filter(|s| live.contains(&s.id.as_str()))
                .map(|s| s.created)
                .max();
            ranked.push(Ranked {
                members: live,
                latest,
                digest: digest(self.instance, first)?,
                used,
            });
        }
        // A row of the last generation whose session is not listed any
        // more (forgotten, or out of the population since) takes no row in
        // this one. Its old row stays as that generation's history.
        Ok(cut(generation, ranked))
    }

    fn plan_deal<'a>(
        &self,
        generation: u64,
        group: &'a OriginGroup,
        first_seen: &str,
        scored: bool,
    ) -> Result<Rows<'a>> {
        let live = self.live(group)?;
        let existing = self.standing(&live, scored)?;
        let mut new = Vec::new();
        for id in live {
            if self.lookup(id)?.is_none() {
                new.push(id);
            }
        }
        let row = match existing {
            Some(row) => row,
            None => {
                // Every member forgotten: nothing to deal, and nothing to
                // write back.
                if new.is_empty() {
                    return Ok(Vec::new());
                }
                ensure!(new.contains(&first_seen), "first sighting missing");
                let ordinal = match self.index.values().map(|r| r.row.ordinal).max() {
                    None => 0,
                    Some(last) => last.checked_add(1).context("no free ordinal")?,
                };
                deal(generation, ordinal, &digest(self.instance, first_seen)?)?
            }
        };
        Ok(new.into_iter().map(|id| (id, row)).collect())
    }
}

// Check the latest cut even if every row in it has been forgotten.
// An older generation must never become writable again (§2).
fn current(conn: &Connection, generation: u64) -> Result<String> {
    let latest = conn
        .query_row(
            "SELECT generation,state FROM graph_generation ORDER BY generation DESC LIMIT 1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    let (number, state) = latest.context("missing generation")?;
    ensure!(
        number == i64::try_from(generation)? && state != "retired",
        "not the current generation"
    );
    ensure!(
        matches!(state.as_str(), "cut" | "predicted" | "scored"),
        "unknown generation state"
    );
    Ok(state)
}

impl Memory {
    pub(crate) fn manifest_row(&self, generation: u64, session: &str) -> Result<Option<Row>> {
        let tx = self.conn.unchecked_transaction()?;
        ensure!(task::version(&tx)? == 11, "manifest requires schema v11");
        task::require_live(&tx)?;
        let key = digest(&self.instance, session)?;
        let rows = load(&tx, generation, Some(&key))?;
        Ok(rows.get(&key).map(|r| r.row))
    }

    /// Read the previous assignments under the same reservation as the
    /// write. A racing forget or join cannot invalidate the plan mid-cut.
    pub(crate) fn write_manifest<'a>(
        &mut self,
        generation: u64,
        change: Change<'a>,
    ) -> Result<Impact<'a>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(task::version(&tx)? == 11, "manifest requires schema v11");
        task::require_live(&tx)?;
        ensure!(generation > 0, "invalid generation");
        let (previous, scored) = match change {
            Change::First(_) => {
                ensure!(generation == 1, "invalid first generation");
                (generation, false)
            }
            Change::Next { .. } => {
                ensure!(generation > 1, "invalid next generation");
                let previous = generation - 1;
                let state = current(&tx, previous)?;
                ensure!(
                    matches!(state.as_str(), "cut" | "scored"),
                    "test awaits scoring"
                );
                if state == "cut" {
                    tx.execute(
                        "UPDATE graph_generation SET state='retired' WHERE generation=?1",
                        [i64::try_from(previous)?],
                    )?;
                }
                (previous, state == "scored")
            }
            _ => (generation, current(&tx, generation)? == "scored"),
        };
        if matches!(change, Change::First(_) | Change::Next { .. }) {
            tx.execute(
                "INSERT INTO graph_generation(generation,state) VALUES(?1,'cut')",
                [i64::try_from(generation)?],
            )?;
        }
        let snapshot = Snapshot {
            instance: &self.instance,
            index: load(&tx, previous, None)?,
            forgotten: forgotten(&tx)?,
        };
        let mut stale = Vec::new();
        let (rows, impact) = match change {
            Change::First(groups) => {
                ensure!(generation == 1 && snapshot.index.is_empty(), "already cut");
                (snapshot.plan_cut(generation, groups, false)?, Impact::None)
            }
            Change::Next { groups } => {
                (snapshot.plan_cut(generation, groups, scored)?, Impact::None)
            }
            Change::Deal { group, first_seen } => (
                snapshot.plan_deal(generation, group, first_seen, scored)?,
                Impact::None,
            ),
            Change::Join {
                left,
                right,
                bridge,
            } => {
                let a = snapshot.complete(left, scored)?;
                let b = snapshot.complete(right, scored)?;
                ensure!(a.ordinal != b.ordinal, "already joined");
                if let Some(id) = bridge {
                    ensure!(snapshot.lookup(id)?.is_none(), "bridge already assigned");
                }
                stale = snapshot.strays([left, right], scored)?;
                let (rows, impact) = join((left, a), (right, b), bridge, scored)?;
                // The plan is over the groups as the census lists them.
                // Drop what was forgotten before anything is written.
                let gone = |id: &str| -> Result<bool> {
                    Ok(snapshot.forgotten.contains(&digest(snapshot.instance, id)?))
                };
                let mut kept = Vec::new();
                for (id, row) in rows {
                    // A group can already hold frozen test rows from an
                    // earlier scored join. They stay frozen through this
                    // one too, whatever the group as a whole now moves to.
                    let frozen = scored
                        && snapshot
                            .lookup(id)?
                            .is_some_and(|old| old.assignment == Test);
                    if !gone(id)? && !frozen {
                        kept.push((id, row));
                    }
                }
                let live = |points: Vec<&'a str>| -> Result<Vec<&'a str>> {
                    let mut out = Vec::new();
                    for id in points {
                        if !gone(id)? {
                            out.push(id);
                        }
                    }
                    Ok(out)
                };
                let impact = match impact {
                    Impact::None => Impact::None,
                    Impact::Dropped(points) => Impact::Dropped(live(points)?),
                    Impact::JoinedAfterScoring { points } => {
                        let points = live(points)?;
                        let [_, lost] = precedence(a, b);
                        score::mark_join(&tx, &snapshot.index, lost)?;
                        Impact::JoinedAfterScoring { points }
                    }
                };
                (kept, impact)
            }
        };
        for id in &stale {
            erase(&tx, id)?;
        }
        let mut written = BTreeSet::new();
        for (id, row) in rows {
            ensure!(written.insert(id), "duplicate manifest session");
            if previous == generation {
                if let Some(old) = snapshot.index.get(&digest(&self.instance, id)?) {
                    erase(&tx, &old.id)?;
                }
            }
            insert(&tx, &self.instance, id, row)?;
        }
        tx.commit()?;
        Ok(impact)
    }
}

#[path = "concept_score.rs"]
pub(crate) mod score;

#[cfg(test)]
#[path = "concept_manifest_tests.rs"]
mod tests;
