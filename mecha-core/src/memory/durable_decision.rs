//! Older stores still need the complete erasure walk. The original table
//! definitions let tests reopen those files without a running producer.
#[cfg(test)]
use anyhow::ensure;
use anyhow::Result;
use rusqlite::Connection;

#[cfg(test)]
pub(super) const SCHEMA: &str = "
CREATE TABLE durable_model (
 id TEXT PRIMARY KEY, generation INTEGER NOT NULL DEFAULT 0,
 read_id TEXT NOT NULL UNIQUE, read_generation INTEGER NOT NULL,
 access_digest TEXT NOT NULL,
 phase TEXT NOT NULL CHECK(phase IN ('active','finalized','cancelled','forgotten')),
 contract_object TEXT, contract_revision TEXT, decision_object TEXT, decision_revision TEXT
);
CREATE TABLE durable_model_attempt (
 model_id TEXT NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('initial','retry')),
 phase TEXT NOT NULL CHECK(phase IN ('unused','indeterminate','settled','assessed')),
 retry_requested INTEGER NOT NULL DEFAULT 0 CHECK(retry_requested IN (0,1)),
 request_object TEXT, request_revision TEXT, result_object TEXT, result_revision TEXT,
 assessment_object TEXT, assessment_revision TEXT,
 PRIMARY KEY(model_id,kind)
);
PRAGMA user_version=4;";

#[cfg(test)]
pub(super) fn require_v4(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        matches!(version, 4 | 5),
        "model lifecycle requires an explicitly created version 4 or 5 store"
    );
    Ok(())
}

pub(super) fn extend_forgotten(conn: &Connection) -> Result<usize> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !matches!(version, 4 | 5) {
        return Ok(0);
    }
    Ok(conn.execute("INSERT OR IGNORE INTO doomed SELECT d.task_object FROM durable_task d JOIN durable_model m ON m.read_id=d.id WHERE m.contract_object IN (SELECT id FROM doomed) OR m.decision_object IN (SELECT id FROM doomed) OR m.id IN (SELECT model_id FROM durable_model_attempt WHERE request_object IN (SELECT id FROM doomed) OR result_object IN (SELECT id FROM doomed) OR assessment_object IN (SELECT id FROM doomed))",[])?)
}
pub(super) fn invalidate_forgotten(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !matches!(version, 4 | 5) {
        return Ok(());
    }
    conn.execute("INSERT OR IGNORE INTO suppression SELECT digest FROM source_item WHERE object_id IN (SELECT id FROM doomed) AND object_id IN (SELECT contract_object FROM durable_model UNION SELECT decision_object FROM durable_model UNION SELECT request_object FROM durable_model_attempt UNION SELECT result_object FROM durable_model_attempt UNION SELECT assessment_object FROM durable_model_attempt)",[])?;
    conn.execute("UPDATE durable_model_attempt SET request_object=NULL,request_revision=NULL,result_object=NULL,result_revision=NULL,assessment_object=NULL,assessment_revision=NULL WHERE model_id IN (SELECT m.id FROM durable_model m JOIN durable_task d ON d.id=m.read_id WHERE d.task_object IN (SELECT id FROM doomed))",[])?;
    conn.execute("UPDATE durable_model SET phase='forgotten',generation=generation+1,contract_object=NULL,contract_revision=NULL,decision_object=NULL,decision_revision=NULL WHERE read_id IN (SELECT id FROM durable_task WHERE task_object IN (SELECT id FROM doomed))",[])?;
    Ok(())
}
