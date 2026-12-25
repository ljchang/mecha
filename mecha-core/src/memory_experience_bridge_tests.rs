use super::*;
use crate::memory::host_capture::ConfirmedCriterion;
use std::{fs, path::PathBuf};

fn criterion() -> ConfirmedCriterion {
    ConfirmedCriterion {
        goal: "task:convert".into(),
        goal_text: "Convert fixture".into(),
        criterion_text: "Rows match fixture".into(),
        criterion_revision: "a".repeat(64),
        confirmation_digest: "b".repeat(64),
    }
}
fn temp() -> PathBuf {
    let root = std::env::temp_dir().join(format!("bridge-authority-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    fs::canonicalize(root).unwrap()
}
#[test]
fn authority_writes_refuse_a_swapped_parent_symlink() {
    use std::os::unix::fs::symlink;
    let root = temp();
    let authority = LocalAuthority::create(&root.join("audit")).unwrap();
    fs::rename(root.join("audit"), root.join("old-audit")).unwrap();
    fs::create_dir(root.join("other")).unwrap();
    symlink(root.join("other"), root.join("audit")).unwrap();
    assert!(authority.withdraw(&"a".repeat(64)).is_err());
    assert_eq!(fs::read_dir(root.join("other")).unwrap().count(), 0);
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn malformed_native_memory_packets_refuse_capture() {
    for result in [
        "not JSON",
        "{}",
        r#"{"memory":{"records":[]}}"#,
        r#"{"memory":{"records":[{"reference":{"object":"x","revision":"y"}}]}}"#,
    ] {
        assert!(memory_packet_references(result).is_err());
    }
}

#[test]
fn contextual_packet_requires_an_exhaustive_consistent_role_map() {
    let reference =
        serde_json::json!({"object":"interpretation-object","revision":"interpretation-revision"});
    let mut packet = serde_json::json!({"memory":{
        "known_at":{"instance":"fixture","sequence":1},"valid_at":null,
        "situation":{"event":"fixture","goal":"task:convert","needs":null},
        "bindings":[],"records":[{"reference":reference,"sequence":1,
          "record":{"kind":"interpretation","data":{"context_key":"context","criterion":criterion(),"host_context_id":"opaque","claim_sources":[],
            "draft":{"interpretation":"provisional","claims":[],"judgments":[],"prediction":null,
              "grounding":{"offered":0,"dropped":0,"dropped_by":{},"unresolved_goals":0},"model":"authored","producer_version":"v1"}}},
          "possible_time":false,"required_scopes":[],"private_data":true,"untrusted_input":true}],
        "incomplete":true,"needs_unavailable":true,"budget_omitted":false,"evidence_limit":"fixture"
    }});
    assert!(
        memory_packet_references(&packet.to_string()).is_err(),
        "missing roles must refuse"
    );
    let selected = serde_json::json!({"reference":reference,"role":"SelectedCurrent"});
    packet["memory"]["interpretation_roles"] = serde_json::json!([selected]);
    assert_eq!(
        memory_packet_references(&packet.to_string()).unwrap().len(),
        1
    );
    for roles in [
        serde_json::json!([]),
        serde_json::json!([selected, selected]),
        serde_json::json!([{"reference":{"object":"foreign","revision":"foreign"},"role":"SelectedCurrent"}]),
        serde_json::json!([{"reference":reference,"role":"HistoricalDependency"}]),
    ] {
        let mut bad = packet.clone();
        bad["memory"]["interpretation_roles"] = roles;
        assert!(memory_packet_references(&bad.to_string()).is_err());
    }
    let mut bad = packet.clone();
    bad["memory"]["situation"]["goal"] = serde_json::json!("task:other");
    assert!(memory_packet_references(&bad.to_string()).is_err());
    let mut bad = packet.clone();
    bad["memory"]["interpretation_roles"][0]["extra"] = serde_json::json!(true);
    assert!(memory_packet_references(&bad.to_string()).is_err());
    packet["memory"]["records"] = serde_json::json!([]);
    assert!(memory_packet_references(&packet.to_string()).is_err());
    packet["memory"]["interpretation_roles"] = serde_json::json!([]);
    assert!(memory_packet_references(&packet.to_string())
        .unwrap()
        .is_empty());
}

// A path can be replaced between publication and an authority check. Opening
// a pipe must fail without waiting for a writer.
#[test]
fn bounded_read_refuses_leaf_and_parent_symlinks_and_fifos() {
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };
    let root = temp();
    let parent = root.join("real");
    fs::create_dir(&parent).unwrap();
    let path = parent.join("out.json");
    fs::write(&path, b"[]").unwrap();
    assert_eq!(bounded_read(&path, 2).unwrap(), b"[]");
    assert!(bounded_read(&path, 1).is_err());
    symlink(&parent, root.join("linked")).unwrap();
    symlink(&path, root.join("out.json")).unwrap();
    let fifo = root.join("pipe");
    let fifo_c = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: the NUL-terminated path remains live, and the mode is ordinary.
    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
    for path in [root.join("linked/out.json"), root.join("out.json"), fifo] {
        assert!(bounded_read(&path, 2).is_err());
    }
    fs::remove_dir_all(root).unwrap();
}
