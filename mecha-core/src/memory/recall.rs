//! Evidence-only BM25 baseline with source-revision receipts and bounded windows.
use super::{sql::*, *};
use anyhow::{ensure, Result};
use rusqlite::{params, Connection, Statement};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct RecallQuery {
    pub text: String,
    pub known_at: Snapshot,
    pub account: Option<String>,
    pub session_id: Option<String>,
    /// Half-open occurrence interval; unknown timestamps are excluded if set.
    pub occurred_after: Option<String>,
    pub occurred_before: Option<String>,
    pub limit: usize,
    pub neighbors: usize,
    /// Total serialized Hit bytes (anchors + context); whole records only.
    pub max_bytes: usize,
}

#[derive(Debug, Serialize)]
pub struct RecallHit {
    /// Lower BM25 values rank earlier. This is not a confidence probability.
    pub bm25: f64,
    pub anchor: Hit,
    pub context: Vec<Hit>,
}

/// Internal diagnostic; public recall callers retain their original result shape.
pub(super) struct RecallBatch<S> {
    pub hits: Vec<SelectedAnchor<S>>,
    pub budget_omitted: bool,
    /// For a hand-over nobody asked for, the question's uncommon words.
    pub telling: Option<Vec<String>>,
}

pub(super) struct SelectedAnchor<S> {
    pub score: S,
    pub anchor: Hit,
    pub context: Vec<Hit>,
}

pub(super) struct RankedRow<S> {
    pub reference: RevisionRef,
    pub sequence: i64,
    pub score: S,
}

impl<S> RecallBatch<S> {
    pub(super) fn candidates(&self) -> Vec<Hit> {
        self.hits
            .iter()
            .map(|hit| hit.anchor.clone())
            .chain(self.hits.iter().flat_map(|hit| hit.context.clone()))
            .collect()
    }
}

impl Memory {
    pub fn recall(&self, query: &RecallQuery, access: &Access) -> Result<Vec<RecallHit>> {
        self.recall_filtered(query, None, access)
    }

    /// Require a literal name/phrase in each anchor before top-k selection.
    /// unicode61 normalizes case, diacritics and punctuation, without stemming.
    /// This is mention matching, not entity/alias resolution. Neighbors need not match.
    pub fn recall_mention(
        &self,
        query: &RecallQuery,
        mention: &str,
        access: &Access,
    ) -> Result<Vec<RecallHit>> {
        let expression = mention_expression(mention)?;
        self.recall_filtered(query, Some(&expression), access)
    }

    fn recall_filtered(
        &self,
        query: &RecallQuery,
        mention: Option<&str>,
        access: &Access,
    ) -> Result<Vec<RecallHit>> {
        let tx = self.conn.unchecked_transaction()?;
        let selection = SourceChecks::new(self.source_guard.as_deref());
        let hits = self.recall_in(query, mention, access, &tx, Some(&selection))?;
        let final_checks = SourceChecks::new(self.source_guard.as_deref());
        let mut checked = Vec::new();
        for hit in hits.hits {
            let mut valid =
                authorized_with_guard(&tx, &hit.anchor.reference, access, Some(&final_checks))?;
            for neighbor in &hit.context {
                valid &=
                    authorized_with_guard(&tx, &neighbor.reference, access, Some(&final_checks))?;
            }
            if valid {
                let mut hit = hit;
                hit.anchor.label(&tx)?;
                for neighbor in &mut hit.context {
                    neighbor.label(&tx)?;
                }
                checked.push(RecallHit {
                    bm25: hit.score,
                    anchor: hit.anchor,
                    context: hit.context,
                });
            }
        }
        tx.commit()?;
        Ok(checked)
    }

    /// Shared reader for a complete context assembled in one read transaction.
    pub(super) fn recall_in(
        &self,
        query: &RecallQuery,
        mention: Option<&str>,
        access: &Access,
        tx: &Connection,
        guard: Option<&dyn host_capture::ExternalSourceGuard>,
    ) -> Result<RecallBatch<f64>> {
        let (query, expression) = self.check_recall_in(query, mention, access, tx)?;
        let mut conversations = HashMap::new();
        let scorer = eligible_index(tx, &query, access, mention.is_some(), guard, |hit, _, _| {
            if let (true, Record::Evidence(e)) = (self.unasked, &hit.record) {
                conversations.insert(hit.reference.revision.clone(), conversation(e));
            }
            Ok(())
        })?;
        let bearing = if self.unasked {
            Some(bearing(&scorer, &query.text, &conversations)?)
        } else {
            None
        };
        let mut statement = lexical_statement(&scorer, mention)?;
        let rows = lexical_rows(&mut statement, &expression, mention)?.filter(|row| {
            match (&bearing, row) {
                (Some((revisions, _)), Ok(row)) => revisions.contains(&row.reference.revision),
                _ => true,
            }
        });
        let mut batch = budgeted_recall(&query, access, tx, guard, rows)?;
        batch.telling = bearing.map(|(_, telling)| telling);
        Ok(batch)
    }

    /// Hold every recall on this handle to `crate::relevance`: it is for a
    /// hand-over the harness makes, which nobody asked for.
    pub(crate) fn set_unasked(&mut self) {
        self.unasked = true;
    }

    pub(super) fn check_recall_in(
        &self,
        query: &RecallQuery,
        mention: Option<&str>,
        access: &Access,
        tx: &Connection,
    ) -> Result<(RecallQuery, String)> {
        self.check_access(access)?;
        ensure!(
            query.limit > 0 && query.limit <= 100,
            "limit must be 1..=100"
        );
        ensure!(query.neighbors <= 8, "neighbors must be 0..=8");
        ensure!(
            query.max_bytes > 0 && query.max_bytes <= 1_000_000,
            "evidence budget must be 1..=1000000 bytes"
        );
        ensure!(
            !query.text.trim().is_empty() && query.text.len() <= 4096,
            "invalid recall text"
        );
        ensure!(
            query.session_id.is_none() || query.account.is_some(),
            "session filter requires account"
        );
        let mut query = query.clone();
        query.occurred_after = query
            .occurred_after
            .as_deref()
            .map(normalize_time)
            .transpose()?;
        query.occurred_before = query
            .occurred_before
            .as_deref()
            .map(normalize_time)
            .transpose()?;
        if let (Some(a), Some(b)) = (&query.occurred_after, &query.occurred_before) {
            ensure!(a < b, "occurrence interval must be nonempty");
        }
        // Literal terms only; OR admits partial overlap for a ranked baseline.
        let mut expression = super::validate_recall_query(&query.text)?.replace(" AND ", " OR ");
        if let Some(name) = mention {
            // Descriptive terms rank results but cannot exclude a named record.
            expression = format!("({expression}) OR {name}");
        }
        ensure!(
            query.known_at.instance == self.instance
                && query.known_at.sequence >= 0
                && query.known_at.sequence <= sequence(tx)?,
            "invalid or foreign snapshot"
        );
        Ok((query, expression))
    }
}

/// The conversation a record is from: what a transcript's line says, what a
/// capture's receipt says, else the session a captured passage's id begins
/// with. A source with none of them stands for itself.
pub(super) fn conversation(e: &Capture) -> String {
    #[derive(serde::Deserialize)]
    struct Receipt {
        identity: Identity,
    }
    #[derive(serde::Deserialize)]
    struct Identity {
        session_id: String,
    }
    if let Some(meta) = &e.transcript {
        return meta.session_id.clone();
    }
    if e.source.connector.starts_with("host-capture-projection-") {
        if let Ok(receipt) = serde_json::from_str::<Receipt>(&e.text) {
            return receipt.identity.session_id;
        }
    }
    e.source.id.split(':').next().unwrap_or_default().into()
}

/// The records that share enough uncommon words with the query, or hold
/// every word of it (`crate::relevance`), and the uncommon words. Counted
/// over `scorer`, which holds only what this caller may read, so how common a word
/// is tells nothing of a record it may not.
fn bearing(
    scorer: &Connection,
    text: &str,
    conversations: &HashMap<String, String>,
) -> Result<(HashSet<String>, Vec<String>)> {
    let all: HashSet<_> = conversations.values().collect();
    let mut statement = scorer.prepare("SELECT revision FROM evidence WHERE evidence MATCH ?1")?;
    // Two words of one stem are one word, by the index's own stemmer.
    scorer.execute_batch(
        "CREATE VIRTUAL TABLE asked USING fts5(term,tokenize='porter unicode61');",
    )?;
    let mut shared: HashMap<String, usize> = HashMap::new();
    let mut held: HashMap<String, usize> = HashMap::new();
    let mut asked = 0;
    let mut telling = Vec::new();
    let terms: BTreeSet<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| crate::relevance::telling(w))
        .map(str::to_lowercase)
        .collect();
    for term in terms {
        let expression = format!("\"{term}\"");
        if scorer.query_row(
            "SELECT EXISTS(SELECT 1 FROM asked WHERE asked MATCH ?1)",
            [&expression],
            |r| r.get(0),
        )? {
            continue;
        }
        scorer.execute("INSERT INTO asked VALUES (?1)", [&term])?;
        let holding = statement
            .query_map([&expression], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        asked += 1;
        for revision in &holding {
            *held.entry(revision.clone()).or_default() += 1;
        }
        let said: HashSet<_> = holding
            .iter()
            .filter_map(|r| conversations.get(r))
            .collect();
        if crate::relevance::uncommon(said.len(), all.len()) {
            for revision in holding {
                *shared.entry(revision).or_default() += 1;
            }
            telling.push(term);
        }
    }
    let revisions = held
        .into_iter()
        .filter(|(revision, words)| {
            shared.get(revision).copied().unwrap_or_default() >= crate::relevance::SHARED
                || (*words == asked && asked >= crate::relevance::SHARED)
        })
        .map(|(revision, _)| revision)
        .collect();
    Ok((revisions, telling))
}

pub(super) fn lexical_statement<'a>(
    scorer: &'a Connection,
    mention: Option<&str>,
) -> Result<Statement<'a>> {
    let sql = if mention.is_some() {
        "SELECT revision,object_id,seq,bm25(evidence) FROM evidence
         WHERE evidence MATCH ?1 AND revision IN
           (SELECT revision FROM mentions WHERE mentions MATCH ?2)
         ORDER BY bm25(evidence),CAST(seq AS INTEGER) DESC,revision"
    } else {
        "SELECT revision,object_id,seq,bm25(evidence) FROM evidence
         WHERE evidence MATCH ?1 AND ?2 IS NULL
         ORDER BY bm25(evidence),CAST(seq AS INTEGER) DESC,revision"
    };
    Ok(scorer.prepare(sql)?)
}

pub(super) fn lexical_rows<'a>(
    statement: &'a mut Statement<'_>,
    expression: &str,
    mention: Option<&str>,
) -> Result<impl Iterator<Item = Result<RankedRow<f64>>> + 'a> {
    let rows = statement.query_map(params![expression, mention], |r| {
        Ok(RankedRow {
            reference: RevisionRef {
                revision: r.get(0)?,
                object: r.get(1)?,
            },
            sequence: r.get(2)?,
            score: r.get(3)?,
        })
    })?;
    Ok(rows.map(|row| Ok(row?)))
}

/// Select whole eligible anchors before spending remaining bytes on neighbors.
pub(super) fn budgeted_recall<S>(
    query: &RecallQuery,
    access: &Access,
    tx: &Connection,
    guard: Option<&dyn host_capture::ExternalSourceGuard>,
    rows: impl IntoIterator<Item = Result<RankedRow<S>>>,
) -> Result<RecallBatch<S>> {
    let mut hits = Vec::new();
    let mut budget_omitted = false;
    let mut remaining = query.max_bytes;
    for row in rows {
        let RankedRow {
            reference,
            sequence,
            score,
        } = row?;
        let Some(record) = lookup(tx, &reference)? else {
            continue;
        };
        let Some(anchor) = eligible(tx, reference, sequence, record, query, access, guard)? else {
            continue;
        };
        let size = serde_json::to_vec(&anchor)?.len();
        if size > remaining {
            budget_omitted = true;
            continue;
        }
        remaining -= size;
        hits.push(SelectedAnchor {
            score,
            anchor,
            context: Vec::new(),
        });
        if hits.len() == query.limit {
            break;
        }
    }
    // Reserve the budget for anchors before spending it on context.
    for hit in &mut hits {
        let Record::Evidence(e) = &hit.anchor.record else {
            unreachable!()
        };
        let Some(meta) = &e.transcript else { continue };
        if query.neighbors == 0 {
            continue;
        }
        let low = meta.line.saturating_sub(query.neighbors);
        let high = meta.line.saturating_add(query.neighbors);
        let mut neighbors = tx.prepare(
            "SELECT r.id,r.object_id,r.seq,r.payload FROM revision r
                 WHERE r.seq<=?1 AND r.lifecycle='active'
                 AND json_extract(r.payload,'$.data.source.connector')='mecha-session-jsonl'
                 AND json_extract(r.payload,'$.data.source.account')=?2
                 AND json_extract(r.payload,'$.data.transcript.session_id')=?3
                 AND json_extract(r.payload,'$.data.transcript.line') BETWEEN ?4 AND ?5
                 AND r.id<>?6 AND NOT EXISTS (SELECT 1 FROM revision newer
                   WHERE newer.object_id=r.object_id AND newer.seq>r.seq AND newer.seq<=?1)
                 ORDER BY abs(json_extract(r.payload,'$.data.transcript.line')-?7),r.seq",
        )?;
        let rows = neighbors.query_map(
            params![
                query.known_at.sequence,
                e.source.account,
                meta.session_id,
                low as i64,
                high as i64,
                hit.anchor.reference.revision,
                meta.line as i64
            ],
            |r| {
                Ok((
                    RevisionRef {
                        revision: r.get(0)?,
                        object: r.get(1)?,
                    },
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )?;
        for row in rows {
            let (reference, seq, payload) = row?;
            let record = serde_json::from_str(&payload)?;
            let Some(neighbor) = eligible(tx, reference, seq, record, query, access, guard)? else {
                continue;
            };
            let size = serde_json::to_vec(&neighbor)?.len();
            if size <= remaining {
                remaining -= size;
                hit.context.push(neighbor);
            } else {
                budget_omitted = true;
            }
        }
        hit.context.sort_by_key(|h| match &h.record {
            Record::Evidence(e) => e.transcript.as_ref().map(|m| m.line),
            _ => None,
        });
    }
    Ok(RecallBatch {
        hits,
        budget_omitted,
        telling: None,
    })
}

pub(super) fn eligible(
    conn: &Connection,
    reference: RevisionRef,
    seq: i64,
    record: Record,
    query: &RecallQuery,
    access: &Access,
    guard: Option<&dyn host_capture::ExternalSourceGuard>,
) -> Result<Option<Hit>> {
    let Record::Evidence(ref e) = record else {
        return Ok(None);
    };
    if e.transcript.as_ref().is_some_and(|m| m.fields.is_empty())
        || query
            .account
            .as_ref()
            .is_some_and(|a| *a != e.source.account)
        || query
            .session_id
            .as_ref()
            .is_some_and(|s| e.transcript.as_ref().is_none_or(|m| m.session_id != *s))
    {
        return Ok(None);
    }
    if query.occurred_after.is_some() || query.occurred_before.is_some() {
        let Some(at) = &e.occurred_at else {
            return Ok(None);
        };
        if query.occurred_after.as_ref().is_some_and(|a| at < a)
            || query.occurred_before.as_ref().is_some_and(|b| at >= b)
        {
            return Ok(None);
        }
    }
    if task::contains_task(conn, &reference)?
        || interpretation::contains_interpretation(conn, &reference)?
        || !authorized_with_guard(conn, &reference, access, guard)?
        || !fresh(conn, &reference, query.known_at.sequence)?
    {
        return Ok(None);
    }
    // One of these is built for every stored passage a query may rank; the
    // origin is read later, for the few that are delivered.
    Ok(Some(Hit::unlabelled(conn, reference, seq, record, false)?))
}

/// Correctness-first prototype: scan indexed evidence and index the eligible
/// corpus per query. No disk scratch or cross-scope/future ranking statistics.
pub(super) fn eligible_index(
    conn: &Connection,
    query: &RecallQuery,
    access: &Access,
    with_mentions: bool,
    guard: Option<&dyn host_capture::ExternalSourceGuard>,
    mut on_eligible: impl FnMut(&Hit, &str, &str) -> Result<()>,
) -> Result<Connection> {
    // FTS5 uses collection-wide statistics. Filtering the persistent index in
    // a WHERE clause would still allow hidden/future rows to affect ranks.
    let mut scorer = Connection::open_in_memory()?;
    scorer.execute_batch("PRAGMA temp_store=MEMORY;
        CREATE VIRTUAL TABLE evidence USING fts5(revision UNINDEXED,object_id UNINDEXED,seq UNINDEXED,text,tokenize='porter unicode61');")?;
    if with_mentions {
        scorer.execute_batch("CREATE VIRTUAL TABLE mentions USING fts5(revision UNINDEXED,text,tokenize='unicode61');")?;
    }
    let mut statement = conn.prepare(&format!(
        "SELECT r.id,r.object_id,r.seq,r.payload,memory_fts.text
         FROM memory_fts JOIN revision r ON r.id=memory_fts.revision
         JOIN object o ON o.id=r.object_id
         WHERE o.kind='evidence' AND r.lifecycle='active' AND r.seq<=?1
         AND {}
         AND NOT EXISTS (SELECT 1 FROM revision newer
             WHERE newer.object_id=r.object_id AND newer.seq>r.seq AND newer.seq<=?1)",
        super::kept::VISIBLE_TO_RECALL
    ))?;
    let rows = statement.query_map([query.known_at.sequence], |r| {
        Ok((
            RevisionRef {
                revision: r.get(0)?,
                object: r.get(1)?,
            },
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;
    let tx = scorer.transaction()?;
    {
        let mut insert = tx.prepare("INSERT INTO evidence VALUES (?1,?2,?3,?4)")?;
        for row in rows {
            let (reference, seq, payload, text) = row?;
            let record = serde_json::from_str(&payload)?;
            if let Some(hit) = eligible(conn, reference, seq, record, query, access, guard)? {
                on_eligible(&hit, &payload, &text)?;
                if with_mentions {
                    tx.execute(
                        "INSERT INTO mentions VALUES (?1,?2)",
                        params![hit.reference.revision, text],
                    )?;
                }
                insert.execute(params![
                    hit.reference.revision,
                    hit.reference.object,
                    seq,
                    text
                ])?;
            }
        }
    }
    tx.commit()?;
    Ok(scorer)
}

// Use the same literal syntax and unicode61 semantics for source validation and recall.
pub(super) fn mention_expression(mention: &str) -> Result<String> {
    ensure!(
        !mention.trim().is_empty() && mention.len() <= 256,
        "invalid required mention"
    );
    fts_expression(mention)?;
    Ok(format!("\"{}\"", mention.replace('"', "\"\"")))
}
pub(super) fn text_has_mention(text: &str, mention: &str) -> Result<bool> {
    let expression = mention_expression(mention)?;
    let conn = Connection::open_in_memory()?;
    conn.execute_batch("PRAGMA temp_store=MEMORY; CREATE VIRTUAL TABLE visible USING fts5(text, tokenize='unicode61');")?;
    conn.execute("INSERT INTO visible VALUES (?1)", [text])?;
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM visible WHERE visible MATCH ?1)",
        [expression],
        |r| r.get(0),
    )?)
}
