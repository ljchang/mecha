//! Structural concepts have no general memory reader. A graph revision is one
//! immutable contribution. Depending on the shared node instead would lose
//! which evidence a prediction used when one of two supports disappears.

use super::{recovery, sql, task, Memory, RevisionRef, SourceKey};
use anyhow::{ensure, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

pub(super) const MANIFEST_LOCATOR: &str = "concept-manifest-v1";

// Keep the generation even when its last row goes. Only the number,
// state and which sides lost rows survive. No session content or key
// enters this table, so a forget has nothing to remove from it.
const SCHEMA: &str = "
CREATE TABLE graph_node (
    id TEXT PRIMARY KEY NOT NULL, identity TEXT NOT NULL UNIQUE CHECK(json_valid(identity)),
    stable_kind TEXT, stable_value TEXT, least_trusted TEXT NOT NULL,
    CHECK((stable_kind IS NULL) = (stable_value IS NULL))
);
CREATE TABLE graph_record (
    id TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL CHECK(length(source)=64),
    node TEXT REFERENCES graph_node(id), evidence TEXT NOT NULL CHECK(json_valid(evidence)),
    body TEXT NOT NULL CHECK(json_valid(body)), inputs INTEGER NOT NULL CHECK(inputs>=0)
);
CREATE INDEX graph_by_source ON graph_record(source);
CREATE INDEX graph_support ON graph_record(node);
CREATE TABLE graph_input (
    output TEXT NOT NULL REFERENCES graph_record(id) ON DELETE CASCADE,
    input TEXT NOT NULL REFERENCES graph_record(id) ON DELETE CASCADE,
    PRIMARY KEY(output,input), CHECK(output<>input)
);
CREATE INDEX graph_dependents ON graph_input(input,output);
CREATE TABLE graph_native (
    output TEXT NOT NULL REFERENCES graph_record(id) ON DELETE CASCADE,
    input TEXT NOT NULL REFERENCES revision(id), PRIMARY KEY(output,input)
);
CREATE INDEX graph_by_revision ON graph_native(input,output);
CREATE TABLE graph_generation (
    generation INTEGER PRIMARY KEY CHECK(generation>0),
    state TEXT NOT NULL CHECK(state IN ('cut','predicted','scored','retired')),
    lost_train INTEGER NOT NULL DEFAULT 0 CHECK(lost_train IN (0,1)),
    lost_test INTEGER NOT NULL DEFAULT 0 CHECK(lost_test IN (0,1))
);
PRAGMA user_version=11;
";

pub(super) fn validate_schema(conn: &Connection) -> Result<()> {
    // Check the keys, indexes and cascade rules too. A missing reverse link
    // would let an output outlive the evidence that produced it.
    for ddl in SCHEMA
        .split(';')
        .map(str::trim)
        .filter(|s| s.starts_with("CREATE "))
    {
        let present: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE sql=?1)",
            [ddl],
            |r| r.get(0),
        )?;
        ensure!(present, "invalid concept graph schema");
    }
    let broken: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM graph_record r WHERE
           r.inputs <> (SELECT count(*) FROM graph_input WHERE output=r.id)
                     + (SELECT count(*) FROM graph_native WHERE output=r.id))
         OR EXISTS(SELECT 1 FROM graph_node n WHERE NOT EXISTS
           (SELECT 1 FROM graph_record WHERE node=n.id))
         OR EXISTS(SELECT 1 FROM pragma_foreign_key_check('graph_record'))
         OR EXISTS(SELECT 1 FROM pragma_foreign_key_check('graph_input'))
         OR EXISTS(SELECT 1 FROM pragma_foreign_key_check('graph_native'))",
        [],
        |r| r.get(0),
    )?;
    ensure!(!broken, "incomplete concept graph dependencies");
    Ok(())
}

// This key is fixed even before migration. A session can be forgotten before
// the first projection exists, and a later account must not reopen it.
pub(super) fn source(session: &str) -> SourceKey {
    SourceKey {
        connector: "host-concept-graph-v1".into(),
        account: "session".into(),
        id: format!("{session}:graph"),
    }
}

pub(super) fn suppress_session(conn: &Connection, instance: &str, session: &str) -> Result<bool> {
    let version = task::version(conn)?;
    // Only the session schemas have a migration path to the graph.
    if version < 8 {
        return Ok(false);
    }
    let digest = sql::source_digest(instance, &source(session))?;
    conn.execute("INSERT OR IGNORE INTO suppression VALUES (?1)", [&digest])?;
    Ok(version == 11
        && conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM graph_record WHERE source=?1)",
            [&digest],
            |r| r.get::<_, bool>(0),
        )?)
}

/// Run after the ordinary dependency walk has reached its fixed point. No
/// ordinary record can depend on a graph revision, so this walk is one-way.
pub(super) fn invalidate_forgotten(conn: &Connection) -> Result<usize> {
    if task::version(conn)? != 11 {
        return Ok(0);
    }
    // Remember a loss on the affected side before erasing its rows.
    // A join also erases rows, but must never look like a forget (§7).
    conn.execute(
        "WITH lost AS (
            SELECT json_extract(body,'$.artifact.data') AS data FROM graph_record
            WHERE source IN (SELECT digest FROM suppression)
              AND json_extract(body,'$.artifact.kind')='manifest'
              AND json_extract(evidence,'$.locator')=?1
         ), sides AS (
            SELECT json_extract(data,'$.generation') AS g,
                   json_extract(data,'$.assignment') AS side FROM lost WHERE json_valid(data)
         )
         UPDATE graph_generation SET
            lost_train=lost_train OR generation IN (SELECT g FROM sides WHERE side='train'),
            lost_test=lost_test OR generation IN (SELECT g FROM sides WHERE side='test')
         WHERE state IN ('cut','predicted') AND generation IN (SELECT g FROM sides)",
        [MANIFEST_LOCATOR],
    )?;
    let removed = conn.execute(
        "WITH RECURSIVE erased(id) AS (
           SELECT id FROM graph_record WHERE source IN (SELECT digest FROM suppression)
           UNION SELECT output FROM graph_native WHERE input IN
             (SELECT id FROM revision WHERE object_id IN (SELECT id FROM doomed))
           UNION SELECT output FROM graph_native WHERE input IN
             (SELECT r.id FROM revision r JOIN source_item i ON i.object_id=r.object_id
              JOIN suppression s ON s.digest=i.digest)
           UNION SELECT output FROM graph_input JOIN erased ON input=erased.id
         ) DELETE FROM graph_record WHERE id IN (SELECT id FROM erased)",
        [],
    )?;
    // Delete the last value with its last sighting. Never recalculate a
    // survivor's word here: losing outside evidence cannot make it local.
    conn.execute(
        "DELETE FROM graph_node WHERE NOT EXISTS
        (SELECT 1 FROM graph_record WHERE node=graph_node.id)",
        [],
    )?;
    Ok(removed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trust {
    Owner,
    OwnStore,
    Outside,
    #[serde(other)]
    Unknown,
}

impl Trust {
    fn word(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::OwnStore => "own_store",
            Self::Outside => "outside",
            Self::Unknown => "unknown",
        }
    }

    fn read(value: rusqlite::types::ValueRef<'_>) -> Self {
        match value.as_str() {
            Ok("owner") => Self::Owner,
            Ok("own_store") => Self::OwnStore,
            Ok("outside") => Self::Outside,
            _ => Self::Unknown,
        }
    }
}

/// Whether a graph record of a suppressed session is still in the store.
/// A restore asks this after its purge and does not take the purge's word:
/// the record's source is a digest in the namespace `suppression` holds.
pub(super) fn retained_suppressed(conn: &Connection) -> Result<bool> {
    if task::version(conn)? != 11 {
        return Ok(false);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM graph_record WHERE source IN (SELECT digest FROM suppression))",
        [],
        |r| r.get(0),
    )?)
}

/// A historical copy must carry today's restrictions, even if the sighting
/// that tightened a value came and went entirely after the snapshot.
pub(super) fn restore_trust(conn: &Connection, current: &Connection) -> Result<()> {
    let mut nodes = conn.prepare(
        "SELECT id,least_trusted FROM graph_node WHERE json_extract(identity,'$.kind')='entity'",
    )?;
    let rows = nodes
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, Trust::read(r.get_ref(1)?)))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, old) in rows {
        // A value the live store no longer holds was forgotten there, and
        // the staged copy's own purge should have taken it first. Refuse by
        // name if it did not.
        let now = current
            .query_row(
                "SELECT least_trusted FROM graph_node WHERE id=?1",
                [&id],
                |r| Ok(Trust::read(r.get_ref(0)?)),
            )
            .optional()?
            .ok_or_else(|| {
                anyhow::anyhow!("restore holds a graph value the live store has forgotten")
            })?;
        conn.execute(
            "UPDATE graph_node SET least_trusted=?1 WHERE id=?2",
            [old.max(now).word(), &id],
        )?;
    }
    Ok(())
}

// The writer is staged before its first producer (design steps 5 and 6).
#[allow(dead_code)]
pub(crate) mod write {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum NodeKind {
        Episode,
        Call,
        Role,
        Entity,
        Outcome,
        Concept,
        #[serde(other)]
        Unknown,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum EdgeKind {
        ValueMatch,
        Mentions,
        Targets,
        Attempted,
        Changed,
        SameTool,
        SameValue,
        DiffersIn,
        IssuedBefore,
        CompletedBefore,
        Failed,
        Succeeded,
        PartOf,
        EndedIn,
        FailedThenSucceeded,
        Fills,
        InstanceOf,
        IncludesInstancesOf,
        ComposedOf,
        CoOccurs,
        Enabled,
        Caused,
        AnalogousTo,
        Explains,
        #[serde(other)]
        Unknown,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum Stage {
        Candidate,
        Tested,
        Provisional,
        Held,
        Retired,
        #[serde(other)]
        Unknown,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum Artifact {
        Manifest,
        Index,
        QueuedWork,
        Weight,
        LearnedType,
        Prediction,
        ShadowLog,
        Score,
        ScoreNote,
        #[serde(other)]
        Unknown,
    }

    #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
    pub(crate) struct GraphRef(pub(in crate::memory) String);

    #[derive(Debug, Serialize, Deserialize)]
    pub(crate) struct Node {
        pub kind: NodeKind,
        /// Service and account (workspace for a path), or the canonical encoding version.
        pub namespace: String,
        pub id: String,
    }

    pub(crate) struct Identifier {
        pub kind: String,
        pub value: String,
    }

    #[derive(Debug, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum Channel {
        Observed,
        Derived,
        Proposed,
        #[serde(other)]
        Unknown,
    }

    #[derive(Debug, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum Corroboration {
        Unverified,
        Repeated,
        Confirmed,
        #[serde(other)]
        Unknown,
    }

    #[derive(Debug, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum Completeness {
        Full,
        Partial,
        #[serde(other)]
        Unknown,
    }

    /// Keep evidence and its provenance on the contribution. Storing these
    /// on a shared node would retain them after their session was forgotten.
    #[derive(Debug, Serialize, Deserialize)]
    pub(crate) struct Evidence {
        pub locator: String,
        pub digest: [u8; 32],
        pub channel: Channel,
        pub corroboration: Corroboration,
        pub completeness: Completeness,
        pub occurred_at: Option<String>,
        pub scopes: BTreeSet<String>,
    }

    // An edge holds references, never a second copy of a value or its word.
    // The lifecycle is evidence-dependent too, so it cannot live on the
    // shared identity left behind when just one support is lost.
    #[derive(Debug, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum Body {
        Support,
        Sighting(Trust),
        Edge {
            kind: EdgeKind,
            from: GraphRef,
            to: GraphRef,
        },
        Lifecycle {
            concept: GraphRef,
            stage: Stage,
        },
        Artifact {
            kind: Artifact,
            data: String,
        },
    }

    /// Name every consulted input, including uncited counterexamples. A future
    /// reader must enforce the scopes and source guards of the whole closure.
    pub(crate) struct Projection<'a> {
        pub session: &'a str,
        pub evidence: Evidence,
        pub consulted: &'a [GraphRef],
        pub revisions: &'a [RevisionRef],
    }

    impl Memory {
        /// Explicit keyed v10 to v11 migration. Opening never opts a store in.
        pub(crate) fn enable_concept_graph(&mut self) -> Result<()> {
            ensure!(
                self.storage_access().is_encrypted(),
                "graph migration requires keyed storage"
            );
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure!(
                task::version(&tx)? == 10,
                "graph migration requires schema v10"
            );
            task::require_live(&tx)?;
            recovery::inventory::integrity(&tx)?;
            ensure!(
                sql::identity(&tx)? == (self.instance.clone(), self.domain.clone()),
                "graph migration identity changed"
            );
            tx.execute_batch(SCHEMA)?;
            validate_schema(&tx)?;
            tx.commit()?;
            Ok(())
        }

        pub(crate) fn support_node(&mut self, p: Projection<'_>, node: Node) -> Result<GraphRef> {
            ensure!(
                !matches!(node.kind, NodeKind::Unknown | NodeKind::Entity),
                "expected a structural node"
            );
            self.project(p, Some((node, None)), Body::Support)
        }

        pub(crate) fn sight_entity(
            &mut self,
            p: Projection<'_>,
            node: Node,
            stable: Option<Identifier>,
            trust: Trust,
        ) -> Result<GraphRef> {
            ensure!(node.kind == NodeKind::Entity, "expected an entity");
            self.project(p, Some((node, stable)), Body::Sighting(trust))
        }

        pub(crate) fn derive_graph(&mut self, p: Projection<'_>, body: Body) -> Result<GraphRef> {
            ensure!(
                !matches!(body, Body::Support | Body::Sighting(_)),
                "missing graph node"
            );
            self.project(p, None, body)
        }

        fn validate_projection(p: &Projection<'_>) -> Result<()> {
            ensure!(
                !p.session.is_empty()
                    && p.session.len() <= 128
                    && p.session
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                "invalid graph session"
            );
            Self::validate_evidence(&p.evidence)
        }

        fn validate_evidence(evidence: &Evidence) -> Result<()> {
            // The unknown words exist for the load path. A producer that
            // writes one has lost what it knew, and for corroboration that
            // is not the cautious end of the scale.
            ensure!(
                !matches!(evidence.channel, Channel::Unknown)
                    && !matches!(evidence.corroboration, Corroboration::Unknown)
                    && !matches!(evidence.completeness, Completeness::Unknown),
                "unknown graph evidence"
            );
            sql::validate_text(&evidence.locator)?;
            sql::validate_scopes(&evidence.scopes)?;
            if let Some(at) = &evidence.occurred_at {
                sql::normalize_time(at)?;
            }
            Ok(())
        }

        fn project(
            &mut self,
            p: Projection<'_>,
            node: Option<(Node, Option<Identifier>)>,
            body: Body,
        ) -> Result<GraphRef> {
            Self::validate_projection(&p)?;
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure!(task::version(&tx)? == 11, "graph writes require schema v11");
            task::require_live(&tx)?;
            let reference = Self::project_in(&tx, &self.instance, p, node, body)?;
            tx.commit()?;
            Ok(reference)
        }

        // A cut or score holds the reservation across all its rows.
        // Keep the projection and suppression checks on every record.
        #[cfg(feature = "memory-prototype")]
        pub(in crate::memory) fn insert_artifact(
            tx: &rusqlite::Transaction<'_>,
            instance: &str,
            p: Projection<'_>,
            kind: Artifact,
            data: String,
        ) -> Result<GraphRef> {
            Self::validate_projection(&p)?;
            Self::project_in(tx, instance, p, None, Body::Artifact { kind, data })
        }

        fn project_in(
            tx: &rusqlite::Transaction<'_>,
            instance: &str,
            p: Projection<'_>,
            node: Option<(Node, Option<Identifier>)>,
            body: Body,
        ) -> Result<GraphRef> {
            let digest = sql::source_digest(instance, &source(p.session))?;
            let suppressed: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM suppression WHERE digest=?1)",
                [&digest],
                |r| r.get(0),
            )?;
            ensure!(!suppressed, "graph session was forgotten");

            let mut inputs: BTreeSet<_> = p.consulted.iter().map(|r| &r.0).collect();
            match &body {
                Body::Edge { kind, from, to } => {
                    ensure!(*kind != EdgeKind::Unknown, "unknown graph edge");
                    for endpoint in [from, to] {
                        node_kind(tx, endpoint)?;
                        inputs.insert(&endpoint.0);
                    }
                }
                Body::Lifecycle { concept, stage } => {
                    ensure!(
                        *stage != Stage::Unknown && node_kind(tx, concept)? == NodeKind::Concept,
                        "invalid concept lifecycle"
                    );
                    inputs.insert(&concept.0);
                }
                Body::Artifact { kind, data } => {
                    ensure!(*kind != Artifact::Unknown, "unknown graph artifact");
                    sql::validate_text(data)?;
                }
                Body::Support | Body::Sighting(_) => {}
            }
            for input in &inputs {
                check_input(tx, input)?;
            }
            let mut native = BTreeSet::new();
            for reference in p.revisions {
                sql::current(tx, reference)?;
                ensure!(sql::fresh(tx, reference, i64::MAX)?, "stale graph source");
                ensure!(
                    !source_suppressed(tx, &reference.object)?,
                    "forgotten graph source"
                );
                native.insert(&reference.revision);
            }
            let node = node
                .map(|(key, stable)| {
                    let trust = match body {
                        Body::Sighting(word) => Some(word),
                        _ => None,
                    };
                    retain_node(tx, key, stable, trust)
                })
                .transpose()?;
            Self::store_graph_record(tx, digest, node, p.evidence, &body, inputs, native)
        }

        // Inherit the score's source. The scored session can have left
        // the census, so the join may know only its stored digest (§2).
        #[cfg(feature = "memory-prototype")]
        pub(in crate::memory) fn insert_score_note(
            tx: &rusqlite::Transaction<'_>,
            score: GraphRef,
            evidence: Evidence,
            data: String,
        ) -> Result<()> {
            Self::validate_evidence(&evidence)?;
            check_input(tx, &score.0)?;
            let digest: String = tx.query_row(
                "SELECT source FROM graph_record WHERE id=?1 AND json_extract(body,'$.artifact.kind')='score'",
                [&score.0], |r| r.get(0),
            )?;
            // The same refusal every other record gets: nothing new is
            // written under a source that was forgotten.
            let suppressed: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM suppression WHERE digest=?1)",
                [&digest],
                |r| r.get(0),
            )?;
            ensure!(!suppressed, "graph session was forgotten");
            sql::validate_text(&data)?;
            Self::store_graph_record(
                tx,
                digest,
                None,
                evidence,
                &Body::Artifact {
                    kind: Artifact::ScoreNote,
                    data,
                },
                BTreeSet::from([&score.0]),
                BTreeSet::new(),
            )?;
            Ok(())
        }

        fn store_graph_record(
            tx: &rusqlite::Transaction<'_>,
            digest: String,
            node: Option<String>,
            evidence: Evidence,
            body: &Body,
            inputs: BTreeSet<&String>,
            native: BTreeSet<&String>,
        ) -> Result<GraphRef> {
            let id = Uuid::new_v4().to_string();
            let evidence = serde_json::to_string(&evidence)?;
            let body = serde_json::to_string(body)?;
            let count = i64::try_from(inputs.len() + native.len())?;
            tx.execute(
                "INSERT INTO graph_record(id,source,node,evidence,body,inputs)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                params![id, digest, node, evidence, body, count],
            )?;
            for input in inputs {
                tx.execute("INSERT INTO graph_input VALUES(?1,?2)", [&id, input])?;
            }
            for input in native {
                tx.execute("INSERT INTO graph_native VALUES(?1,?2)", [&id, input])?;
            }
            Ok(GraphRef(id))
        }
    }

    pub(in crate::memory) fn node_kind(
        conn: &Connection,
        reference: &GraphRef,
    ) -> Result<NodeKind> {
        let key: String = conn
            .query_row(
                "SELECT n.identity FROM graph_node n JOIN graph_record r ON n.id=r.node WHERE r.id=?1",
                [&reference.0],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("graph endpoint is not a node"))?;
        let node: Node = serde_json::from_str(&key)?;
        ensure!(node.kind != NodeKind::Unknown, "unknown graph endpoint");
        Ok(node.kind)
    }

    fn check_input(conn: &Connection, id: &str) -> Result<()> {
        let mut query = conn.prepare(
            "WITH RECURSIVE lineage(id) AS (
                SELECT ?1 UNION SELECT input FROM graph_input JOIN lineage ON output=lineage.id
             ) SELECT g.source,s.digest,r.object_id,r.id FROM lineage l
               LEFT JOIN graph_record g ON g.id=l.id LEFT JOIN suppression s ON s.digest=g.source
               LEFT JOIN graph_native n ON n.output=l.id LEFT JOIN revision r ON r.id=n.input",
        )?;
        let mut rows = query.query([id])?;
        while let Some(row) = rows.next()? {
            ensure!(
                row.get::<_, Option<String>>(0)?.is_some()
                    && row.get::<_, Option<String>>(1)?.is_none(),
                "missing or forgotten graph input"
            );
            if let Some(object) = row.get(2)? {
                let reference = RevisionRef {
                    object,
                    revision: row.get(3)?,
                };
                ensure!(sql::fresh(conn, &reference, i64::MAX)?, "stale graph input");
                ensure!(
                    !source_suppressed(conn, &reference.object)?,
                    "forgotten graph input"
                );
            }
        }
        Ok(())
    }

    /// A suppressed source may still be in the store: `Memory::suppress`
    /// erases nothing. Both input paths read the one table, so an ordinary
    /// revision is held to the bar a graph ancestor is.
    fn source_suppressed(conn: &Connection, object: &str) -> Result<bool> {
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM source_item i JOIN suppression s ON s.digest=i.digest
             WHERE i.object_id=?1)",
            [object],
            |r| r.get(0),
        )?)
    }

    fn retain_node(
        conn: &Connection,
        key: Node,
        stable: Option<Identifier>,
        trust: Option<Trust>,
    ) -> Result<String> {
        sql::validate_text(&key.namespace)?;
        sql::validate_text(&key.id)?;
        let identity = serde_json::to_string(&key)?;
        let (kind, value) = match stable {
            Some(s) => {
                sql::validate_text(&s.kind)?;
                sql::validate_text(&s.value)?;
                (Some(s.kind), Some(s.value))
            }
            None => (None, None),
        };
        let existing = conn
            .query_row(
                "SELECT id,stable_kind IS ?2 AND stable_value IS ?3,least_trusted
                 FROM graph_node WHERE identity=?1",
                params![identity, kind, value],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, bool>(1)?,
                        Trust::read(r.get_ref(2)?),
                    ))
                },
            )
            .optional()?;
        if let Some((id, matches, previous)) = existing {
            ensure!(matches, "conflicting graph identifier");
            if let Some(word) = trust {
                conn.execute(
                    "UPDATE graph_node SET least_trusted=?1 WHERE id=?2",
                    [previous.max(word).word(), &id],
                )?;
            }
            return Ok(id);
        }
        let id = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO graph_node VALUES(?1,?2,?3,?4,?5)",
            // `none` is the design's word for a node that holds no value
            // (§5.3). It is no `Trust` word on purpose: on an entity it
            // reads as damage, the most restrictive.
            params![id, identity, kind, value, trust.map_or("none", Trust::word)],
        )?;
        Ok(id)
    }
}

#[cfg(all(test, feature = "memory-prototype"))]
#[path = "concept_graph_tests.rs"]
pub(super) mod tests;
