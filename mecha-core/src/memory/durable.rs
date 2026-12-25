//! Older stores still need the complete erasure walk. The original table
//! definitions let tests reopen those files without a running producer.
#[cfg(test)]
use anyhow::ensure;
use anyhow::Result;
use rusqlite::Connection;

#[cfg(test)]
pub(super) const SCHEMA: &str = "
CREATE TABLE durable_task (
 id TEXT PRIMARY KEY, generation INTEGER NOT NULL DEFAULT 0,
 access_digest TEXT NOT NULL,
 phase TEXT NOT NULL CHECK(phase IN ('ready','indeterminate','observed','reconsidering','committed','cancelled','forgotten')),
 acquisition_spent INTEGER NOT NULL DEFAULT 0 CHECK(acquisition_spent IN (0,1)),
 reconsideration_spent INTEGER NOT NULL DEFAULT 0 CHECK(reconsideration_spent IN (0,1)),
 task_object TEXT, task_revision TEXT,
 observation_object TEXT, observation_revision TEXT,
 attempt_object TEXT, attempt_revision TEXT,
 decision_object TEXT, decision_revision TEXT
);
PRAGMA user_version=3;";

#[cfg(test)]
pub(super) fn require_legacy_v3(conn: &Connection) -> Result<()> {
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        v == 3,
        "supplied reconsideration requires version 3; v4 requires model validation"
    );
    Ok(())
}
#[cfg(test)]
pub(super) fn require_read_schema(conn: &Connection) -> Result<()> {
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        matches!(v, 3..=5),
        "durable lifecycle requires an explicitly created version 3, 4 or 5 store"
    );
    Ok(())
}

pub(super) fn extend_forgotten(conn: &Connection) -> Result<usize> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !matches!(version, 3..=5) {
        return Ok(0);
    }
    Ok(conn.execute("INSERT OR IGNORE INTO doomed SELECT task_object FROM durable_task WHERE task_object IN (SELECT id FROM doomed) OR observation_object IN (SELECT id FROM doomed) OR attempt_object IN (SELECT id FROM doomed) OR decision_object IN (SELECT id FROM doomed)",[])?)
}
pub(super) fn invalidate_forgotten(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if matches!(version, 3..=5) {
        // Suppress only lifecycle-owned Capture keys. A caller holding old content
        // cannot re-ingest an erased task/result under its former source identity;
        // unrelated generic capture/reimport semantics stay unchanged.
        conn.execute("INSERT OR IGNORE INTO suppression SELECT digest FROM source_item WHERE object_id IN (SELECT id FROM doomed) AND object_id IN (SELECT task_object FROM durable_task UNION SELECT observation_object FROM durable_task UNION SELECT attempt_object FROM durable_task UNION SELECT decision_object FROM durable_task)", [])?;
        conn.execute("UPDATE durable_task SET phase='forgotten',generation=generation+1,task_object=NULL,task_revision=NULL,observation_object=NULL,observation_revision=NULL,attempt_object=NULL,attempt_revision=NULL,decision_object=NULL,decision_revision=NULL WHERE task_object IN (SELECT id FROM doomed)",[])?;
    }
    Ok(())
}
