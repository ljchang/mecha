use super::{
    recall_tests::query,
    transcript_tests::{access, Fixture},
    *,
};

fn capture(connector: &str, id: &str, text: &str) -> Capture {
    Capture {
        source: SourceKey {
            connector: connector.into(),
            account: "a".into(),
            id: id.into(),
        },
        text: text.into(),
        occurred_at: None,
        scopes: access().scopes,
        transcript: None,
    }
}

fn all(db: &Memory, text: &str) -> Vec<Hit> {
    db.search_reporting(
        &Query {
            text: text.into(),
            known_at: db.snapshot().unwrap(),
            valid_at: None,
            include_possible: true,
            limit: 1000,
        },
        &access(),
    )
    .unwrap()
    .0
}

/// One connector's records come back whole and oldest first, whatever else
/// the store holds, and a record that was captured again is read once, as
/// it now stands.
#[test]
fn one_connectors_records_are_read_whole_and_no_others() {
    let mut f = Fixture::new();
    f.db.capture(capture("host-episode-v1", "s:a", "first"))
        .unwrap();
    f.db.capture(capture("other", "s:b", "not asked for"))
        .unwrap();
    f.db.capture(capture("host-episode-v1", "s:c", "second"))
        .unwrap();
    f.db.capture(capture("host-episode-v1", "s:a", "first, revised"))
        .unwrap();
    let kept = f.db.kept("host-episode-v1", &access()).unwrap();
    let texts: Vec<&str> = kept.records.iter().map(|(_, c)| c.text.as_str()).collect();
    assert_eq!(texts, ["second", "first, revised"]);
    assert_eq!(kept.unreadable, 0);
    assert!(f.db.kept("absent", &access()).unwrap().records.is_empty());
}

/// A hidden connector's record is read by its own reader and by neither
/// search nor recall, with or without words to match; a record beside it
/// under an ordinary connector is found by both.
#[test]
fn a_hidden_connectors_record_is_left_out_of_search_and_recall() {
    let mut f = Fixture::new();
    let hidden = format!("{HIDDEN_FROM_RECALL}function-v1");
    let appraisal = format!("{HIDDEN_APPRAISALS}v1");
    f.db.capture(capture(&hidden, "h", "amber lantern helper"))
        .unwrap();
    f.db.capture(capture(&appraisal, "s:appraisal", "amber lantern reading"))
        .unwrap();
    f.db.capture(capture("other", "o", "amber lantern note"))
        .unwrap();
    assert_eq!(f.db.kept(&hidden, &access()).unwrap().records.len(), 1);
    assert_eq!(f.db.kept(&appraisal, &access()).unwrap().records.len(), 1);
    for text in ["", "amber lantern"] {
        let hits = all(&f.db, text);
        assert_eq!(hits.len(), 1, "{text:?}");
        let Record::Evidence(found) = &hits[0].record else {
            panic!("evidence")
        };
        assert_eq!(found.source.connector, "other");
    }
    let recalled =
        f.db.recall(&query(&f.db, "amber lantern"), &access())
            .unwrap();
    assert_eq!(recalled.len(), 1);
}

/// The filter is SQL text with the prefixes and their lengths spelled in
/// it: a prefix renamed here and not there would serve what it hides.
#[test]
fn the_recall_filter_names_the_hidden_prefixes() {
    for prefix in [HIDDEN_FROM_RECALL, HIDDEN_APPRAISALS] {
        let test = format!(",1,{}),'')<>'{prefix}'", prefix.len());
        assert!(kept::VISIBLE_TO_RECALL.contains(&test), "{test}");
    }
}

/// A derived capture goes when what it was made from is forgotten, and is
/// passed over once its input has been replaced; an input the store does
/// not hold is refused.
#[test]
fn a_derived_capture_follows_what_it_was_made_from() {
    let mut f = Fixture::new();
    let from =
        f.db.capture(capture("support", "gone:call:f1", "a program"))
            .unwrap();
    let other =
        f.db.capture(capture("support", "stays:call:f2", "another"))
            .unwrap();
    f.db.capture_derived(capture("function", "f1", "def f1(): ..."), &[from])
        .unwrap();
    f.db.capture_derived(capture("function", "f2", "def f2(): ..."), &[other])
        .unwrap();
    let missing = RevisionRef {
        object: "none".into(),
        revision: "none".into(),
    };
    assert!(f
        .db
        .capture_derived(capture("function", "f3", "def f3(): ..."), &[missing])
        .is_err());
    assert_eq!(f.db.kept("function", &access()).unwrap().records.len(), 2);

    f.db.forget_session("gone").unwrap();
    let left = f.db.kept("function", &access()).unwrap();
    let ids: Vec<&str> = left
        .records
        .iter()
        .map(|(_, c)| c.source.id.as_str())
        .collect();
    assert_eq!(ids, ["f2"]);

    // Its input replaced: the function is no longer current.
    f.db.capture(capture("support", "stays:call:f2", "another, changed"))
        .unwrap();
    assert!(f.db.kept("function", &access()).unwrap().records.is_empty());
}
