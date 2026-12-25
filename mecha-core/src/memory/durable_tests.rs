//! Legacy files link each item back to the read that led to it. A forget
//! can start at any sibling, including an unfinished attempt after a crash.
use super::*;
use anyhow::Result;
use rusqlite::params;
use serde_json::json;

fn legacy(version: i64, dir: &std::path::Path) -> Result<Memory> {
    let schemas = [
        durable::SCHEMA,
        durable_decision::SCHEMA,
        durable_action::SCHEMA,
    ];
    let path = dir.join("old.memory-prototype.sqlite");
    Memory::create_schema(
        &path,
        "synthetic-demo",
        &schemas[..(version - 2) as usize].concat(),
    )?;
    let db = Memory::open(&path)?;
    durable::require_read_schema(&db.conn)?;
    assert_eq!(durable::require_legacy_v3(&db.conn).is_ok(), version == 3);
    assert_eq!(durable_decision::require_v4(&db.conn).is_ok(), version >= 4);
    assert_eq!(durable_action::require_v5(&db.conn).is_ok(), version == 5);
    Ok(db)
}

const READ: &[&str] = &["task", "observation", "attempt", "decision"];
const MODEL: &[&str] = &["contract", "decision"];
const ATTEMPT: &[&str] = &["request", "result", "assessment"];
const ACTION: &[&str] = &["spec", "observation", "feedback"];

fn evidence(id: &str) -> Capture {
    Capture {
        source: fixture::source_key(id),
        text: format!("erasedcanary {id}"),
        occurred_at: None,
        scopes: fixture::access().scopes,
        transcript: None,
    }
}

fn check_erasure(version: i64, table: &str, field: &str) -> Result<()> {
    let root = crate::testdir::TestDir::new("legacy");
    let mut db = legacy(version, &root)?;
    db.conn.execute_batch("INSERT INTO durable_task(id,access_digest,phase,acquisition_spent) VALUES('read','digest','indeterminate',1)")?;
    let mut tables = vec![("durable_task", READ)];
    if version >= 4 {
        db.conn.execute_batch("INSERT INTO durable_model(id,read_id,read_generation,access_digest,phase) VALUES('model','read',0,'digest','active');
            INSERT INTO durable_model_attempt(model_id,kind,phase) VALUES('model','initial','settled')")?;
        tables.extend([("durable_model", MODEL), ("durable_model_attempt", ATTEMPT)]);
    }
    if version == 5 {
        db.conn.execute_batch("INSERT INTO durable_action(id,model_id,model_generation,access_digest,phase) VALUES('action','model',0,'digest','indeterminate')")?;
        tables.push(("durable_action", ACTION));
    }
    let mut root_revision = None;
    let mut siblings = Vec::new();
    for (name, fields) in &tables {
        for col in *fields {
            let input = evidence(&format!("{name}-{col}"));
            let entry = db.capture(input.clone())?;
            db.conn.execute(
                &format!("UPDATE {name} SET {col}_object=?1,{col}_revision=?2"),
                params![entry.object, entry.revision],
            )?;
            if let Some(root) = &root_revision {
                db.conn.execute(
                    "INSERT INTO dependency(output,input) VALUES(?1,?2)",
                    params![entry.revision, root],
                )?;
            } else {
                root_revision = Some(entry.revision);
            }
            siblings.push(input);
        }
    }
    drop(db);
    let path = root.join("old.memory-prototype.sqlite");
    let mut db = Memory::open(&path)?;
    let report = db.forget(&fixture::source_key(&format!("{table}-{field}")))?;
    assert_eq!(report.revisions, siblings.len());
    drop(db);
    let mut db = Memory::open(&path)?;
    assert_eq!(task::version(&db.conn)?, version);
    for input in siblings {
        assert!(db.is_suppressed(&input.source)?);
        assert!(db.capture(input).is_err());
    }
    for (name, fields) in tables {
        for col in fields {
            let empty: bool = db.conn.query_row(
                &format!("SELECT {col}_object IS NULL AND {col}_revision IS NULL FROM {name}"),
                [],
                |r| r.get(0),
            )?;
            assert!(empty, "{name}.{col}");
        }
        if name != "durable_model_attempt" {
            let forgotten: bool = db.conn.query_row(
                &format!("SELECT phase='forgotten' AND generation=1 FROM {name}"),
                [],
                |r| r.get(0),
            )?;
            assert!(forgotten, "{name}");
        }
    }
    let bytes = std::fs::read(&path)?;
    assert!(!bytes
        .windows(b"erasedcanary".len())
        .any(|w| w == b"erasedcanary"));
    Ok(())
}

#[test]
fn forgetting_observation_also_erases_sibling_attempt_and_task_content() -> Result<()> {
    for field in READ {
        check_erasure(3, "durable_task", field)?;
    }
    Ok(())
}
#[test]
fn every_model_sibling_forgets_the_entire_lifecycle_and_suppresses_recapture() -> Result<()> {
    for field in MODEL {
        check_erasure(4, "durable_model", field)?;
    }
    for field in ATTEMPT {
        check_erasure(4, "durable_model_attempt", field)?;
    }
    Ok(())
}
#[test]
fn forgotten_action_sibling_erases_all_model_and_read_content_and_suppresses_recapture(
) -> Result<()> {
    for field in ACTION {
        check_erasure(5, "durable_action", field)?;
    }
    Ok(())
}

#[test]
fn retaining_concept_cannot_downgrade_lifecycle_version_gate() -> Result<()> {
    let dir = crate::testdir::TestDir::new("version");
    let mut db = legacy(3, &dir)?;
    let mut refs = Vec::new();
    for (id, text) in [
        ("one", "A pending permit delayed the synthetic route."),
        (
            "two",
            "The synthetic route needed a backup while a permit was pending.",
        ),
    ] {
        let mut source = evidence(id);
        source.source.id = id.into();
        source.text = text.into();
        refs.push(db.capture(source).unwrap());
    }
    let req = db
        .prepare_concept(&refs, &db.snapshot().unwrap(), &fixture::access())
        .unwrap();
    let draft = json!({"name":"Synthetic permit planning","principle":"A pending permit can require an alternative route.","applicability":"Synthetic routes with permits.","support":[{"source_id":refs[0].revision,"field":"","quote":"pending permit"},{"source_id":refs[1].revision,"field":"","quote":"permit was pending"}],"counterexamples":[]});
    db.retain_concept(req, &draft.to_string(), &fixture::access(), None)
        .unwrap();
    assert_eq!(
        db.conn
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
    Ok(())
}
