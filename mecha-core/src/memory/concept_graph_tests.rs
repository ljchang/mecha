use super::{write::*, *};
use crate::{
    memory::{
        restore_encrypted, Access, Capture, KeyFilePolicy, Query, RestoreAuthority, StorageAccess,
    },
    memory_session::{SessionMemory, SessionMemoryRequest, SESSION_MEMORY_PROTOCOL},
    testdir::TestDir,
};
use std::{fs, path::Path};

pub(in crate::memory) fn fixture(dir: &Path) -> Result<Memory> {
    // Production migration requires a key. Use the same DDL on a plaintext
    // fixture so the byte checks can see evidence and index content.
    let db =
        Memory::create_supported_situated(&dir.join("graph.memory-prototype.sqlite"), "fixture")?;
    db.conn.execute_batch(include_str!("task_schema.sql"))?;
    db.conn.execute_batch(include_str!("plan_schema.sql"))?;
    db.conn.execute_batch(SCHEMA)?;
    sql::check_identity(&db.conn)?;
    Ok(db)
}

fn projection<'a>(session: &'a str, consulted: &'a [GraphRef]) -> Projection<'a> {
    Projection {
        session,
        evidence: Evidence {
            locator: format!("opal-{session}-locator"),
            digest: [session.as_bytes()[0]; 32],
            channel: Channel::Derived,
            corroboration: Corroboration::Unverified,
            completeness: Completeness::Full,
            occurred_at: None,
            scopes: BTreeSet::new(),
        },
        consulted,
        revisions: &[],
    }
}

fn node(kind: NodeKind, name: &str) -> Node {
    Node {
        kind,
        namespace: "zircon-service/opal".into(),
        id: name.into(),
    }
}

fn sight(db: &mut Memory, session: &str, name: &str, trust: Trust) -> Result<GraphRef> {
    db.sight_entity(
        projection(session, &[]),
        node(NodeKind::Entity, name),
        Some(Identifier {
            kind: "key".into(),
            value: format!("cobalt-{name}-identifier"),
        }),
        trust,
    )
}

fn artifact(
    db: &mut Memory,
    session: &str,
    kind: Artifact,
    inputs: &[GraphRef],
) -> Result<GraphRef> {
    db.derive_graph(
        projection(session, inputs),
        Body::Artifact {
            kind,
            data: format!("zircon-{session}-{kind:?}"),
        },
    )
}

fn count(db: &Memory, table: &str) -> i64 {
    db.conn
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn present(db: &Memory, id: &GraphRef) -> bool {
    db.conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM graph_record WHERE id=?1)",
            [&id.0],
            |r| r.get(0),
        )
        .unwrap()
}

fn populate(db: &mut Memory, session: &str) -> Result<Vec<GraphRef>> {
    let mut ids = vec![];
    for kind in [
        NodeKind::Concept,
        NodeKind::Role,
        NodeKind::Call,
        NodeKind::Episode,
        NodeKind::Outcome,
    ] {
        ids.push(db.support_node(projection(session, &[]), node(kind, session))?);
    }
    ids.push(sight(db, session, session, Trust::Outside)?);
    ids.push(db.derive_graph(
        projection(session, &[]),
        Body::Edge {
            kind: EdgeKind::Mentions,
            from: ids[2].clone(),
            to: ids[5].clone(),
        },
    )?);
    ids.push(db.derive_graph(
        projection(session, &[]),
        Body::Lifecycle {
            concept: ids[0].clone(),
            stage: Stage::Tested,
        },
    )?);
    for kind in [
        Artifact::Manifest,
        Artifact::Index,
        Artifact::QueuedWork,
        Artifact::Weight,
        Artifact::LearnedType,
        Artifact::Prediction,
        Artifact::ShadowLog,
    ] {
        ids.push(artifact(db, session, kind, &ids[..1])?);
    }
    Ok(ids)
}

#[test]
fn every_kind_and_index_follows_only_its_exact_session() -> Result<()> {
    let dir = TestDir::new("graph-purge");
    let mut db = fixture(&dir)?;
    let gone = populate(&mut db, "tulip")?;
    let kept = populate(&mut db, "tulip-1")?;
    assert_eq!(count(&db, "graph_node"), 12);
    assert_eq!(count(&db, "graph_input"), 20);
    assert!(gone.iter().chain(&kept).all(|id| present(&db, id)));
    let path = std::path::PathBuf::from(db.conn.path().unwrap());
    let report = db.forget_session("tulip")?;
    assert_eq!(report.objects, gone.len());
    drop(db);
    let mut db = Memory::open(&path)?;
    assert!(gone.iter().all(|id| !present(&db, id)));
    assert!(kept.iter().all(|id| present(&db, id)));
    assert_eq!(count(&db, "graph_node"), 6);
    assert_eq!(count(&db, "graph_record"), kept.len() as i64);
    assert_eq!(count(&db, "graph_input"), 10);
    assert_eq!(count(&db, "graph_native"), 0);
    assert_eq!(
        db.conn
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    assert_eq!(db.forget_session("tulip")?.objects, 0);
    assert_eq!(db.forget_session("tulip-1")?.objects, kept.len());
    for table in ["graph_node", "graph_record", "graph_input", "graph_native"] {
        assert_eq!(count(&db, table), 0, "{table}");
    }
    Ok(())
}

#[test]
fn scrub_removes_bytes_from_tables_and_indexes() -> Result<()> {
    let dir = TestDir::new("graph-scrub");
    let mut db = fixture(&dir)?;
    populate(&mut db, "vanished")?;
    populate(&mut db, "surviving")?;
    let bytes = |db: &Memory| fs::read(db.conn.path().unwrap()).unwrap();
    let before = bytes(&db);
    db.forget_session("vanished")?;
    let after = bytes(&db);
    let has = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
    for marker in [
        "opal-vanished-locator",
        "cobalt-vanished-identifier",
        "zircon-vanished-Index",
        "vanished",
    ] {
        assert!(has(&before, marker), "missing control {marker}");
        assert!(!has(&after, marker), "left {marker}");
    }
    assert!(has(&after, "cobalt-surviving-identifier"));
    Ok(())
}

#[test]
fn shared_concept_loses_one_support_and_all_its_derivatives() -> Result<()> {
    let dir = TestDir::new("graph-shared");
    let mut db = fixture(&dir)?;
    let concept = || node(NodeKind::Concept, "opal-cycle");
    let a = db.support_node(projection("a", &[]), concept())?;
    let b = db.support_node(projection("b", &[]), concept())?;
    assert_eq!(count(&db, "graph_node"), 1);
    let weight = artifact(&mut db, "b", Artifact::Weight, &[a.clone(), b.clone()])?;
    let mut chain = vec![weight];
    for kind in [
        Artifact::LearnedType,
        Artifact::QueuedWork,
        Artifact::Prediction,
        Artifact::ShadowLog,
    ] {
        let last = chain.last().unwrap();
        chain.push(artifact(&mut db, "b", kind, std::slice::from_ref(last))?);
    }
    let edge = db.derive_graph(
        projection("b", &[]),
        Body::Edge {
            kind: EdgeKind::ComposedOf,
            from: b.clone(),
            to: a.clone(),
        },
    )?;
    chain.push(edge);
    assert!(chain.iter().all(|r| present(&db, r)));
    db.forget_session("a")?;
    assert!(!present(&db, &a));
    assert!(present(&db, &b));
    assert!(chain.iter().all(|r| !present(&db, r)));
    assert_eq!(count(&db, "graph_input"), 0);
    assert_eq!(count(&db, "graph_node"), 1);
    assert!(artifact(&mut db, "b", Artifact::Weight, &[a]).is_err());
    db.forget_session("b")?;
    assert_eq!(count(&db, "graph_node"), 0);
    Ok(())
}

fn trust(db: &Memory) -> Result<Trust> {
    Ok(db
        .conn
        .query_row("SELECT least_trusted FROM graph_node", [], |r| {
            Ok(Trust::read(r.get_ref(0)?))
        })?)
}

#[test]
fn sightings_never_lighten_and_the_last_takes_the_identifier() -> Result<()> {
    let dir = TestDir::new("graph-trust");
    let mut db = fixture(&dir)?;
    let first = sight(&mut db, "a", "garnet", Trust::Outside)?;
    let second = sight(&mut db, "b", "garnet", Trust::OwnStore)?;
    assert_eq!(trust(&db)?, Trust::Outside);
    db.forget_session("a")?;
    assert!(!present(&db, &first) && present(&db, &second));
    assert_eq!(trust(&db)?, Trust::Outside);
    for lighter in [Trust::OwnStore, Trust::Owner] {
        sight(&mut db, "b", "garnet", lighter)?;
        assert_eq!(trust(&db)?, Trust::Outside);
    }
    sight(&mut db, "c", "garnet", Trust::Unknown)?;
    sight(&mut db, "b", "garnet", Trust::Outside)?;
    assert_eq!(trust(&db)?, Trust::Unknown);
    db.forget_session("c")?;
    assert_eq!(trust(&db)?, Trust::Unknown);
    assert_eq!(count(&db, "graph_record"), 4);
    assert_eq!(
        count(
            &db,
            "graph_node WHERE stable_value='cobalt-garnet-identifier'"
        ),
        1
    );
    db.forget_session("b")?;
    assert_eq!(count(&db, "graph_node"), 0);
    Ok(())
}

#[test]
fn unknown_words_degrade_and_unreadable_trust_stays_restrictive() -> Result<()> {
    let dir = TestDir::new("graph-wire");
    let mut db = fixture(&dir)?;
    assert_eq!(serde_json::from_str::<Stage>(r#""later""#)?, Stage::Unknown);
    assert_eq!(
        serde_json::from_str::<NodeKind>(r#""later""#)?,
        NodeKind::Unknown
    );
    assert_eq!(
        serde_json::from_str::<EdgeKind>(r#""later""#)?,
        EdgeKind::Unknown
    );
    assert_eq!(serde_json::from_str::<Trust>(r#""later""#)?, Trust::Unknown);
    for word in [Trust::Owner, Trust::OwnStore, Trust::Outside] {
        sight(&mut db, "a", "zinc", word)?;
        assert_eq!(trust(&db)?, word);
    }
    for damaged in ["'later'", "x'ff'", "'none'"] {
        db.conn.execute(
            &format!("UPDATE graph_node SET least_trusted={damaged}"),
            [],
        )?;
        assert_eq!(trust(&db)?, Trust::Unknown);
        sight(&mut db, "a", "zinc", Trust::Owner)?;
        assert_eq!(trust(&db)?, Trust::Unknown);
    }
    assert!(db
        .sight_entity(
            projection("b", &[]),
            node(NodeKind::Entity, "zinc"),
            None,
            Trust::Owner
        )
        .is_err());
    Ok(())
}

#[test]
fn direct_forget_refuses_new_keys_even_without_a_prior_record() -> Result<()> {
    let dir = TestDir::new("graph-late");
    let mut db = fixture(&dir)?;
    let mut writer = Memory::open(Path::new(db.conn.path().unwrap()))?;
    populate(&mut db, "known")?;
    for session in ["known", "never"] {
        db.forget_session(session)?;
        assert!(writer.is_suppressed(&source(session))?);
        assert!(artifact(&mut writer, session, Artifact::Manifest, &[]).is_err());
        assert!(sight(&mut writer, session, "new-id", Trust::Owner).is_err());
    }
    assert_eq!(count(&db, "graph_node"), 0);
    assert_eq!(count(&db, "graph_record"), 0);
    artifact(&mut writer, "never-2", Artifact::Manifest, &[])?;
    Ok(())
}

fn request(dir: &Path) -> Result<SessionMemoryRequest> {
    for name in ["db", "keys"] {
        crate::create_private_dir(&dir.join(name))?;
    }
    let request = SessionMemoryRequest {
        protocol: SESSION_MEMORY_PROTOCOL.into(),
        db: dir.join("db/opal.memory-prototype.sqlite"),
        key_file: dir.join("keys/key"),
        authority: dir.join("authority"),
        domain: "fixture".into(),
        account: "zircon".into(),
        scopes: Default::default(),
    };
    SessionMemory::initialize(&request)?;
    Ok(request)
}

fn policy(request: &SessionMemoryRequest) -> Result<KeyFilePolicy> {
    KeyFilePolicy::new(&[
        request.db.parent().unwrap().into(),
        request.authority.clone(),
    ])
}

fn version_ten(request: &SessionMemoryRequest) -> Result<Memory> {
    let key = StorageAccess::load_key_file(&request.key_file, &policy(request)?)?;
    let mut db = Memory::open_with_storage(&request.db, key.clone())?;
    db.enable_session_tasks()?;
    db.enable_session_plans()?;
    drop(db);
    Memory::open_with_storage(&request.db, key)
}

#[test]
fn score_notes_validate_the_same_evidence_as_projections() -> Result<()> {
    let dir = TestDir::new("graph-note");
    let mut db = fixture(&dir)?;
    let score = artifact(&mut db, "opal", Artifact::Score, &[])?;
    let tx = db.conn.transaction()?;
    let note = |evidence| Memory::insert_score_note(&tx, score.clone(), evidence, "note".into());
    for i in 0..6 {
        let mut e = projection("opal", &[]).evidence;
        match i {
            0 => e.channel = Channel::Unknown,
            1 => e.corroboration = Corroboration::Unknown,
            2 => e.completeness = Completeness::Unknown,
            3 => e.locator.clear(),
            4 => e.scopes = BTreeSet::from([String::new()]),
            _ => e.occurred_at = Some("invalid".into()),
        }
        assert!(note(e).is_err());
    }
    note(projection("opal", &[]).evidence)?;
    tx.commit()?;
    assert_eq!(count(&db, "graph_record"), 2);
    Ok(())
}

#[test]
fn migration_is_explicit_and_damage_refuses_open() -> Result<()> {
    let dir = TestDir::new("graph-schema");
    let req = request(&dir)?;
    let mut db = version_ten(&req)?;
    assert_eq!(db.session_schema_version()?, 10);
    assert!(artifact(&mut db, "a", Artifact::Index, &[]).is_err());
    db.forget_session("early")?;
    db.enable_concept_graph()?;
    assert_eq!(db.session_schema_version()?, 11);
    assert!(artifact(&mut db, "early", Artifact::Manifest, &[]).is_err());
    assert!(db.enable_concept_graph().is_err());
    let key = db.storage_access();
    Memory::open_read_only_with_storage(&req.db, key.clone())?;
    // The last two leave the definitions alone and damage the rows: a node
    // with no record left, and a record whose input count is not its links.
    db.support_node(projection("kept", &[]), node(NodeKind::Concept, "amber"))?;
    sql::check_identity(&db.conn)?;
    let mut vague = projection("kept", &[]);
    vague.evidence.corroboration = Corroboration::Unknown;
    assert!(db
        .support_node(vague, node(NodeKind::Concept, "amber"))
        .is_err());
    for statement in [
        "DROP TABLE graph_generation",
        "DROP TABLE graph_input",
        "DROP INDEX graph_dependents",
        "ALTER TABLE graph_node RENAME COLUMN least_trusted TO trust",
        "DELETE FROM graph_record",
        "UPDATE graph_record SET inputs=inputs+1",
    ] {
        db.conn.execute_batch("SAVEPOINT damage")?;
        db.conn.execute_batch(statement)?;
        assert!(sql::check_identity(&db.conn).is_err(), "{statement}");
        db.conn
            .execute_batch("ROLLBACK TO damage; RELEASE damage")?;
    }
    db.conn.execute_batch("DROP TABLE graph_native")?;
    drop(db);
    assert!(Memory::open_with_storage(&req.db, key).is_err());
    Ok(())
}

#[test]
fn session_forget_closes_the_post_purge_gap() -> Result<()> {
    let dir = TestDir::new("graph-gap");
    let req = request(&dir)?;
    let mut writer = version_ten(&req)?;
    writer.enable_concept_graph()?;
    let sessions = SessionMemory::open_for_recovery(&req)?;
    sessions.validate_planning()?;
    artifact(&mut writer, "prior", Artifact::Manifest, &[])?;
    for session in ["prior", "absent"] {
        let mut late = None;
        sessions.forget_session_then(session, || {
            late = Some(artifact(&mut writer, session, Artifact::Index, &[]));
        })?;
        assert!(late.unwrap().is_err());
        assert_eq!(count(&writer, "graph_record"), 0);
    }
    artifact(&mut writer, "other", Artifact::Manifest, &[])?;
    // The restore's own check, asked without the purge having run: a
    // record whose session is suppressed and still present is named.
    assert!(!retained_suppressed(&writer.conn)?);
    writer.conn.execute(
        "INSERT INTO suppression SELECT source FROM graph_record",
        [],
    )?;
    assert!(retained_suppressed(&writer.conn)?);
    Ok(())
}

#[test]
fn native_revision_changes_and_purges_reach_graph_descendants() -> Result<()> {
    let dir = TestDir::new("graph-native");
    let mut db = fixture(&dir)?;
    let mut capture = Capture {
        source: SourceKey {
            connector: "opal".into(),
            account: "synthetic".into(),
            id: "a:call".into(),
        },
        text: "quartz".into(),
        occurred_at: None,
        scopes: Default::default(),
        transcript: None,
    };
    let reference = db.capture(capture.clone())?;
    let refs = [reference];
    let input = || Projection {
        revisions: &refs,
        ..projection("b", &[])
    };
    let concept = db.support_node(input(), node(NodeKind::Concept, "amber"))?;
    let inputs = [concept];
    let derived = artifact(&mut db, "b", Artifact::Weight, &inputs)?;
    let access = Access {
        domain: "fixture".into(),
        scopes: Default::default(),
    };
    let query = Query {
        text: String::new(),
        known_at: db.snapshot()?,
        valid_at: None,
        include_possible: true,
        limit: 20,
    };
    assert_eq!(db.search(&query, &access)?.len(), 1);
    capture.text = "new quartz".into();
    db.capture(capture)?;
    assert!(artifact(&mut db, "b", Artifact::Weight, &[derived]).is_err());
    assert!(db
        .support_node(input(), node(NodeKind::Role, "amber"))
        .is_err());
    assert_eq!(count(&db, "graph_native"), 1);
    db.forget_session("a")?;
    for table in ["graph_node", "graph_record", "graph_input", "graph_native"] {
        assert_eq!(count(&db, table), 0, "{table}");
    }

    // A source suppressed and not purged is still in the store. Nothing may
    // be projected over it, and the next purge takes what already was.
    let held = SourceKey {
        connector: "opal".into(),
        account: "synthetic".into(),
        id: "c:call".into(),
    };
    let reference = db.capture(Capture {
        source: held.clone(),
        text: "garnet".into(),
        occurred_at: None,
        scopes: Default::default(),
        transcript: None,
    })?;
    let refs = [reference];
    let over = || Projection {
        revisions: &refs,
        ..projection("d", &[])
    };
    let before = db.support_node(over(), node(NodeKind::Concept, "garnet"))?;
    db.suppress(&[held])?;
    assert!(db
        .support_node(over(), node(NodeKind::Concept, "garnet"))
        .is_err());
    assert!(artifact(&mut db, "d", Artifact::Weight, &[before]).is_err());
    assert_eq!(count(&db, "graph_record"), 1);
    // A purge of something else: the suppressed source's own object is not
    // among the doomed, and what was projected over it goes all the same.
    db.capture(Capture {
        source: SourceKey {
            connector: "opal".into(),
            account: "synthetic".into(),
            id: "e:call".into(),
        },
        text: "jasper".into(),
        occurred_at: None,
        scopes: Default::default(),
        transcript: None,
    })?;
    db.forget_session("e")?;
    assert_eq!(count(&db, "graph_record"), 0);
    assert_eq!(count(&db, "graph_node"), 0);
    Ok(())
}

#[test]
fn encrypted_restore_respects_suppression_and_later_trust() -> Result<()> {
    let dir = TestDir::new("graph-restore");
    let req = request(&dir)?;
    let mut db = version_ten(&req)?;
    db.enable_concept_graph()?;
    let backup = dir.join("db/backup.memory-prototype.sqlite");
    let restored = dir.join("db/restored.memory-prototype.sqlite");
    let key = StorageAccess::generate_key_file(&dir.join("keys/backup"), &policy(&req)?)?;
    let out = StorageAccess::generate_key_file(&dir.join("keys/out"), &policy(&req)?)?;
    let keep = sight(&mut db, "b", "jade", Trust::Owner)?;
    let lose = artifact(&mut db, "a", Artifact::Manifest, &[])?;
    db.backup_encrypted(&backup, key.clone())?;
    sight(&mut db, "a", "jade", Trust::Outside)?;
    db.forget_session("a")?;
    restore_encrypted(
        &backup,
        key,
        &restored,
        out.clone(),
        &RestoreAuthority::current(&req.db, db.storage_access()),
    )?;
    let mut history = Memory::open_with_storage(&restored, out)?;
    assert!(present(&history, &keep));
    assert!(!present(&history, &lose));
    assert_eq!(trust(&history)?, Trust::Outside);
    assert!(artifact(&mut history, "b", Artifact::Manifest, &[]).is_err());
    Ok(())
}
