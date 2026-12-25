//! Older stores still need the complete erasure walk. The original table
//! definitions let tests reopen those files without a running producer.
#[cfg(test)]
use anyhow::ensure;
use anyhow::Result;
use rusqlite::Connection;

#[cfg(test)]
pub(super) const SCHEMA: &str = "
CREATE TABLE durable_action (
 id TEXT PRIMARY KEY, generation INTEGER NOT NULL DEFAULT 0,
 model_id TEXT NOT NULL UNIQUE, model_generation INTEGER NOT NULL,
 access_digest TEXT NOT NULL,
 phase TEXT NOT NULL CHECK(phase IN ('ready','indeterminate','observed','finalized','cancelled','forgotten')),
 spec_object TEXT, spec_revision TEXT,
 observation_object TEXT, observation_revision TEXT,
 feedback_object TEXT, feedback_revision TEXT
);
PRAGMA user_version=5;";

#[cfg(test)]
pub(super) fn require_v5(conn: &Connection) -> Result<()> {
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        v == 5,
        "action lifecycle requires an explicitly created version 5 store"
    );
    Ok(())
}

pub(super) fn extend_forgotten(conn: &Connection) -> Result<usize> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != 5 {
        return Ok(0);
    }
    Ok(conn.execute("INSERT OR IGNORE INTO doomed SELECT d.task_object FROM durable_task d JOIN durable_model m ON m.read_id=d.id JOIN durable_action a ON a.model_id=m.id WHERE a.spec_object IN (SELECT id FROM doomed) OR a.observation_object IN (SELECT id FROM doomed) OR a.feedback_object IN (SELECT id FROM doomed)",[])?)
}
pub(super) fn invalidate_forgotten(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != 5 {
        return Ok(());
    }
    conn.execute("INSERT OR IGNORE INTO suppression SELECT digest FROM source_item WHERE object_id IN (SELECT id FROM doomed) AND object_id IN (SELECT spec_object FROM durable_action UNION SELECT observation_object FROM durable_action UNION SELECT feedback_object FROM durable_action)",[])?;
    conn.execute("UPDATE durable_action SET phase='forgotten',generation=generation+1,spec_object=NULL,spec_revision=NULL,observation_object=NULL,observation_revision=NULL,feedback_object=NULL,feedback_revision=NULL WHERE model_id IN (SELECT m.id FROM durable_model m JOIN durable_task d ON d.id=m.read_id WHERE d.task_object IN (SELECT id FROM doomed))",[])?;
    Ok(())
}
