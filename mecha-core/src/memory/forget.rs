use super::{sql::source_digest, *};
use anyhow::Result;
use rusqlite::TransactionBehavior;

impl Memory {
    /// Purges this prototype's SQLite content, not backups, prior outputs or media.
    /// Conservative object closure also purges older revisions of affected claims.
    pub fn forget(&mut self, source: &SourceKey) -> Result<ForgetReport> {
        let digest = source_digest(&self.instance, source)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT OR IGNORE INTO suppression VALUES (?1)", [&digest])?;
        initialize_doomed(&tx)?;
        tx.execute(
            "INSERT INTO doomed SELECT object_id FROM source_item WHERE digest=?1",
            [&digest],
        )?;
        let PurgeCounts { objects, revisions } = purge_seeded(&tx)?;
        // Persist restrictions and erasure atomically; no model jobs run in this slice.
        tx.execute(
            "UPDATE meta SET security_epoch=security_epoch+1 WHERE singleton=1",
            [],
        )?;
        let epoch: i64 = tx.query_row("SELECT security_epoch FROM meta", [], |r| r.get(0))?;
        // Keep only opaque restricted object IDs and salted source digests.
        tx.commit()?;
        self.conn.execute_batch("VACUUM;")?;
        Ok(ForgetReport {
            objects,
            revisions,
            security_epoch: epoch,
            scope: "local prototype database only",
        })
    }
}

impl Memory {
    /// Suppress sources without purging: a later capture of any is refused.
    /// For keys a caller has just forgotten by other means, or that were
    /// never written; nothing is erased, so no epoch moves and the file is
    /// not rewritten.
    pub fn suppress(&mut self, sources: &[SourceKey]) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for source in sources {
            let digest = source_digest(&self.instance, source)?;
            tx.execute("INSERT OR IGNORE INTO suppression VALUES (?1)", [&digest])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether a source is suppressed: a capture of it would be refused.
    pub fn is_suppressed(&self, source: &SourceKey) -> Result<bool> {
        let digest = source_digest(&self.instance, source)?;
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM suppression WHERE digest=?1)",
            [&digest],
            |r| r.get(0),
        )?)
    }

    /// Purge every record a session left, and what was derived from them.
    ///
    /// A session's records are found by what they say of themselves: a
    /// source id that begins with the session's id and a colon (every host
    /// connector names its sources so), or a transcript pointer naming the
    /// session. A task names its session in its own record and can be
    /// reached no other way: it has no source and may depend on nothing, so
    /// neither a digest nor the dependency walk leads to it; its plans
    /// depend on it and follow. The salted digest cannot be listed by
    /// session, so the payload is what is read. Each source is suppressed first, as
    /// [`Self::forget`] does, so a later capture of the same source is
    /// refused. A session the store never held still blocks later graph
    /// projection, without moving the epoch or vacuuming the file.
    pub fn forget_session(&mut self, session: &str) -> Result<ForgetReport> {
        anyhow::ensure!(!session.is_empty(), "a session has an id");
        let prefix = format!("{session}:");
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        initialize_doomed(&tx)?;
        tx.execute(
            "INSERT OR IGNORE INTO doomed SELECT DISTINCT r.object_id FROM revision r \
             JOIN object o ON o.id=r.object_id WHERE (o.kind='evidence' AND (\
             substr(json_extract(r.payload,'$.data.source.id'),1,length(?1))=?1 \
             OR json_extract(r.payload,'$.data.transcript.session_id')=?2)) \
             OR (o.kind='task' AND json_extract(r.payload,'$.data.session_id')=?2)",
            [&prefix, session],
        )?;
        // Board Tasks span native sessions. Seed them under the same
        // write reservation as the purge, including still-pending writers.
        #[cfg(feature = "memory-prototype")]
        if task::version(&tx)? >= 10 {
            let mut writers = tx.prepare(
                "SELECT DISTINCT p.task_object,json_extract(r.payload,'$.data.session_id'),p.turn_id
                 FROM plan_operation p JOIN revision r ON r.object_id=p.task_object
                 WHERE p.state IN ('pending','audited')
                   AND substr(p.turn_id,1,length(?1))=?1",
            )?;
            let mut rows = writers.query([&prefix])?;
            while let Some(row) = rows.next()? {
                use crate::memory_session::task_steps::{parse_steps_key, parse_writer_turn};
                if parse_steps_key(&row.get::<_, String>(1)?).is_some()
                    && parse_writer_turn(&row.get::<_, String>(2)?)
                        .is_some_and(|(id, _)| id == session)
                {
                    tx.execute(
                        "INSERT OR IGNORE INTO doomed VALUES (?1)",
                        [row.get::<_, String>(0)?],
                    )?;
                }
            }
        }
        // Suppress even an unseen source before the purge. The same write
        // reservation covers this marker and the graph writer's check.
        let graph = concept_graph::suppress_session(&tx, &self.instance, session)?;
        let seeded: i64 = tx.query_row("SELECT count(*) FROM doomed", [], |r| r.get(0))?;
        if seeded == 0 && !graph {
            let epoch: i64 = tx.query_row("SELECT security_epoch FROM meta", [], |r| r.get(0))?;
            tx.commit()?;
            return Ok(ForgetReport {
                objects: 0,
                revisions: 0,
                security_epoch: epoch,
                scope: "local prototype database only",
            });
        }
        tx.execute(
            "INSERT OR IGNORE INTO suppression SELECT digest FROM source_item \
             WHERE object_id IN (SELECT id FROM doomed)",
            [],
        )?;
        let PurgeCounts { objects, revisions } = purge_seeded(&tx)?;
        tx.execute(
            "UPDATE meta SET security_epoch=security_epoch+1 WHERE singleton=1",
            [],
        )?;
        let epoch: i64 = tx.query_row("SELECT security_epoch FROM meta", [], |r| r.get(0))?;
        tx.commit()?;
        self.conn.execute_batch("VACUUM;")?;
        Ok(ForgetReport {
            objects,
            revisions,
            security_epoch: epoch,
            scope: "local prototype database only",
        })
    }
}

pub(super) struct PurgeCounts {
    pub(super) objects: usize,
    pub(super) revisions: usize,
}
pub(super) fn initialize_doomed(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS doomed (id TEXT PRIMARY KEY); DELETE FROM doomed;",
    )?;
    Ok(())
}
/// Caller owns transaction, seeds, epoch and post-commit scrubbing. Keep all
/// lifecycle hooks: ordinary forgetting also supports the older durable schemas.
pub(super) fn purge_seeded(conn: &rusqlite::Connection) -> Result<PurgeCounts> {
    loop {
        let added=conn.execute("INSERT OR IGNORE INTO doomed SELECT r.object_id FROM dependency d JOIN revision i ON i.id=d.input JOIN revision r ON r.id=d.output WHERE i.object_id IN (SELECT id FROM doomed)",[])?;
        let lifecycle_added = host_capture::extend_forgotten(conn)?
            + durable::extend_forgotten(conn)?
            + durable_decision::extend_forgotten(conn)?
            + durable_action::extend_forgotten(conn)?;
        if added + lifecycle_added == 0 {
            break;
        }
    }
    task::invalidate_forgotten(conn)?;
    plan::invalidate_forgotten(conn)?;
    interpretation::invalidate_forgotten(conn)?;
    host_capture::invalidate_forgotten(conn)?;
    durable_action::invalidate_forgotten(conn)?;
    durable_decision::invalidate_forgotten(conn)?;
    durable::invalidate_forgotten(conn)?;
    let graph = concept_graph::invalidate_forgotten(conn)?;
    let objects = usize::try_from(
        conn.query_row("SELECT count(*) FROM doomed", [], |r| r.get::<_, i64>(0))?,
    )?;
    let revisions = usize::try_from(conn.query_row(
        "SELECT count(*) FROM revision WHERE object_id IN (SELECT id FROM doomed)",
        [],
        |r| r.get::<_, i64>(0),
    )?)?;
    conn.execute(
        "INSERT OR IGNORE INTO restriction SELECT id FROM doomed",
        [],
    )?;
    conn.execute_batch("DELETE FROM memory_fts WHERE revision IN (SELECT id FROM revision WHERE object_id IN (SELECT id FROM doomed));
          DELETE FROM scope WHERE revision IN (SELECT id FROM revision WHERE object_id IN (SELECT id FROM doomed));
          DELETE FROM dependency WHERE output IN (SELECT id FROM revision WHERE object_id IN (SELECT id FROM doomed)) OR input IN (SELECT id FROM revision WHERE object_id IN (SELECT id FROM doomed));
          UPDATE revision SET previous=NULL WHERE object_id IN (SELECT id FROM doomed);
          DELETE FROM revision WHERE object_id IN (SELECT id FROM doomed);
          DELETE FROM source_item WHERE object_id IN (SELECT id FROM doomed);
          DELETE FROM doomed;
          INSERT INTO memory_fts(memory_fts) VALUES ('rebuild');")?;
    // Each graph contribution is one immutable revision.
    Ok(PurgeCounts {
        objects: objects + graph,
        revisions: revisions + graph,
    })
}
