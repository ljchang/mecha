//! Shared reply parsing and ordered claim admission for interpretation producers.
//!
//! Pointer interpretation belongs to the caller: graph-local locators and
//! qualified memory source IDs must never be resolved in the same namespace.

use crate::appraisal_store::{
    Assumption, ExpectationKind, ExpectedAct, Grounding, Implication, Judgment,
};
use crate::distill::Malformed;
use crate::message::{CompletionRequest, StopReason, Usage};
use crate::provider::Provider;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub(crate) struct ReplyClaim {
    pub statement: String,
    pub pointer: String,
    pub quote: String,
}

#[derive(Debug)]
pub(crate) struct ReplyDraft {
    pub interpretation: String,
    pub judgments: Vec<Judgment>,
    pub claims: Vec<ReplyClaim>,
    pub prediction: Option<String>,
    pub expected_act: Option<ExpectedAct>,
    pub unreadable_goals: usize,
    /// Entries of a judgment's `because` that were no index: dropped and
    /// counted, the judgment and the reply kept.
    pub unreadable_support: usize,
    /// Hypotheses and lessons written as something other than a sentence,
    /// passed over.
    pub unreadable_notes: usize,
    pub goal_hypotheses: Vec<String>,
    pub lessons: Vec<String>,
    /// Read by the session appraiser only: the memory store's record does
    /// not carry these yet (SITUATED-APPRAISAL-DESIGN §9).
    pub assumed: Vec<Assumption>,
    pub implication: Option<Implication>,
    pub expectation_kind: Option<ExpectationKind>,
}

pub(crate) struct ReplyTurn {
    pub draft: Result<ReplyDraft, Malformed>,
    pub usage: Usage,
    pub elapsed: Duration,
    // Legacy accepts complete JSON at the cap; v2 independently refuses it.
    #[cfg_attr(not(feature = "memory-prototype"), allow(dead_code))]
    pub stop_reason: StopReason,
    #[cfg_attr(not(feature = "memory-prototype"), allow(dead_code))]
    pub reply_bytes: usize,
    /// Provider-reported identity, independent of the requested model alias.
    #[cfg_attr(not(feature = "memory-prototype"), allow(dead_code))]
    pub served_model: String,
}

pub(crate) async fn complete(
    provider: &dyn Provider,
    request: &CompletionRequest,
) -> anyhow::Result<ReplyTurn> {
    let started = Instant::now();
    let response = provider.complete(request, None).await?;
    let elapsed = started.elapsed();
    let text = response.message.text();
    let reply_bytes = text.len();
    let draft = match response.stop_reason {
        StopReason::Refusal => Err(Malformed::Refused),
        stop => parse_reply(&text).map_err(|m| {
            if stop == StopReason::MaxTokens
                && matches!(m, Malformed::NoJson | Malformed::Unreadable)
            {
                Malformed::CutOff
            } else {
                m
            }
        }),
    };
    Ok(ReplyTurn {
        draft,
        usage: response.usage,
        elapsed,
        stop_reason: response.stop_reason,
        reply_bytes,
        served_model: response.model,
    })
}

/// Original indices retained in their offered order and old-to-new support map.
pub(crate) struct ClaimAdmission {
    pub retained: Vec<usize>,
    pub grounding: Grounding,
    kept_at: BTreeMap<usize, usize>,
}

/// Ground before applying the retained-claim cap, preserving refusal precedence.
pub(crate) fn admit_claim_indices(
    offered: usize,
    max_claims: usize,
    mut check: impl FnMut(usize) -> Result<(), String>,
) -> ClaimAdmission {
    let mut admission = ClaimAdmission {
        retained: Vec::new(),
        grounding: Grounding {
            offered,
            ..Grounding::default()
        },
        kept_at: BTreeMap::new(),
    };
    for i in 0..offered {
        let reason = match check(i) {
            Ok(()) if admission.retained.len() >= max_claims => Some("over_cap".into()),
            Ok(()) => {
                admission.kept_at.insert(i, admission.retained.len());
                admission.retained.push(i);
                None
            }
            Err(reason) => Some(reason),
        };
        if let Some(reason) = reason {
            admission.grounding.dropped += 1;
            *admission.grounding.dropped_by.entry(reason).or_default() += 1;
        }
    }
    admission
}

/// Deduplicate in written order. Dropped support is grounding loss, not clipping.
pub(crate) fn remap_support(
    support: impl IntoIterator<Item = usize>,
    admission: &ClaimAdmission,
    max_support: usize,
    clipped: &mut bool,
) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    let mut because = Vec::new();
    for i in support {
        if !seen.insert(i) {
            *clipped = true;
            continue;
        }
        if let Some(k) = admission.kept_at.get(&i).copied() {
            if because.len() >= max_support {
                *clipped = true;
                break;
            }
            because.push(k);
        }
    }
    because
}

pub(crate) fn parse_reply(text: &str) -> std::result::Result<ReplyDraft, Malformed> {
    use crate::appraisal_store::{Bearing, ExpectedAct, Judgment};
    let json = crate::eval::extract_json(text).ok_or(Malformed::NoJson)?;
    let v: Value = serde_json::from_str(&json).map_err(|_| Malformed::Unreadable)?;
    let obj = v.as_object().ok_or(Malformed::Unreadable)?;
    let present = |k: &str| obj.get(k).filter(|v| !v.is_null());
    let string = |k: &'static str| -> std::result::Result<Option<String>, Malformed> {
        match present(k) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(Malformed::Shape(k)),
        }
    };
    let list = |k: &'static str| -> std::result::Result<&[Value], Malformed> {
        match present(k) {
            None => Ok(&[]),
            Some(Value::Array(a)) => Ok(a.as_slice()),
            Some(_) => Err(Malformed::Shape(k)),
        }
    };
    // The two lists that are the model's own notes, read with the
    // leniency support has: an entry that is no sentence is passed over
    // and counted, and a sentence where a list was asked for is a list of
    // one. Refusing the reply for either lost the whole appraisal, claims
    // and judgments with it, to a field nothing is judged by.
    let mut unreadable_notes = 0usize;
    let mut notes = |k: &str| -> Vec<String> {
        match present(k) {
            None => Vec::new(),
            Some(Value::Array(a)) => {
                let kept: Vec<String> = a
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
                unreadable_notes += a.len() - kept.len();
                kept
            }
            Some(Value::String(s)) if s.trim().is_empty() => Vec::new(),
            Some(Value::String(s)) => vec![s.clone()],
            Some(_) => {
                unreadable_notes += 1;
                Vec::new()
            }
        }
    };
    let goal_hypotheses = notes("goal_hypotheses");
    let lessons = notes("lessons");

    let interpretation = string("interpretation")?.unwrap_or_default();
    if interpretation.trim().is_empty() {
        return Err(Malformed::NoInterpretation);
    }

    // How many claims the reply offers: an index at or past it names none
    // of them.
    let offered = list("claims")?.len();
    let mut unreadable_goals = 0usize;
    let mut unreadable_support = 0usize;
    let mut judgments = Vec::new();
    for j in list("judgments")? {
        let j = j.as_object().ok_or(Malformed::Shape("judgments"))?;
        let goal = match j.get("goal").filter(|v| !v.is_null()) {
            None => None,
            Some(Value::String(g)) if g.trim().is_empty() => None,
            Some(Value::String(g)) => match g.trim().parse::<crate::goal::GoalRef>() {
                Ok(g) => Some(g),
                Err(_) => {
                    unreadable_goals += 1;
                    None
                }
            },
            Some(_) => return Err(Malformed::Shape("judgments.goal")),
        };
        let bearing = match j.get("bearing").filter(|v| !v.is_null()) {
            None => Bearing::Unknown,
            Some(Value::String(b)) => Bearing::parse(b),
            Some(_) => return Err(Malformed::Shape("judgments.bearing")),
        };
        // Support is read leniently, as the model's own notes are: an
        // entry that is no index of a claim the reply offers (a sentence,
        // a pointer, a negative number, a number past the last claim) is
        // dropped and counted, and the judgment stands with what is left.
        // Refusing the reply for it cost the whole record, direction and
        // all, and on the local model that was most in-run replies (7 of
        // 10 on 2026-12-11). A dropped entry can only leave a judgment
        // with less support, never with support it did not cite. A number
        // past the last claim was once dropped later and counted nowhere,
        // so the count could read nothing while support was being lost.
        let index = |v: &Value| -> Option<usize> {
            match v {
                Value::Number(n) => n.as_u64().and_then(|i| usize::try_from(i).ok()),
                Value::String(s) => s.trim().parse::<usize>().ok(),
                _ => None,
            }
            .filter(|i| *i < offered)
        };
        let because = match j.get("because").filter(|v| !v.is_null()) {
            None => Vec::new(),
            Some(Value::Array(a)) => {
                let kept: Vec<usize> = a.iter().filter_map(index).collect();
                unreadable_support += a.len() - kept.len();
                kept
            }
            // One index written bare.
            Some(one) => match index(one) {
                Some(i) => vec![i],
                None => {
                    unreadable_support += 1;
                    Vec::new()
                }
            },
        };
        judgments.push(Judgment {
            goal,
            bearing,
            because,
        });
    }

    let mut claims = Vec::new();
    for c in list("claims")? {
        let c = c.as_object().ok_or(Malformed::Shape("claims"))?;
        let field = |k: &'static str| -> std::result::Result<String, Malformed> {
            match c.get(k).filter(|v| !v.is_null()) {
                None => Ok(String::new()),
                Some(Value::String(s)) => Ok(s.clone()),
                Some(_) => Err(Malformed::Shape("claims")),
            }
        };
        claims.push(ReplyClaim {
            statement: field("statement")?,
            pointer: field("pointer")?,
            quote: field("quote")?,
        });
    }

    let mut assumed = Vec::new();
    for a in list("assumed")? {
        // A bare string is the state with no check named.
        let (state, check) = match a {
            Value::String(s) => (s.clone(), String::new()),
            Value::Object(o) => {
                let field = |k: &str| -> std::result::Result<String, Malformed> {
                    match o.get(k).filter(|v| !v.is_null()) {
                        None => Ok(String::new()),
                        Some(Value::String(s)) => Ok(s.clone()),
                        Some(_) => Err(Malformed::Shape("assumed")),
                    }
                };
                (field("state")?, field("check")?)
            }
            _ => return Err(Malformed::Shape("assumed")),
        };
        assumed.push(Assumption { state, check });
    }

    Ok(ReplyDraft {
        assumed,
        implication: string("implication")?
            .as_deref()
            .and_then(Implication::parse),
        expectation_kind: string("expectation_kind")?
            .as_deref()
            .and_then(ExpectationKind::parse),
        interpretation,
        judgments,
        claims,
        prediction: string("prediction")?,
        expected_act: string("expected_act")?
            .as_deref()
            .and_then(ExpectedAct::parse),
        unreadable_goals,
        unreadable_support,
        unreadable_notes,
        goal_hypotheses,
        lessons,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualified_source_ids_survive_parsing_without_legacy_pointer_resolution() {
        let draft = parse_reply(r#"{"interpretation":"A grounded hypothesis","claims":[{"statement":"One","pointer":"source:episode-a/result:shared","quote":"the first source"},{"statement":"Two","pointer":"source:episode-b/result:shared","quote":"the second source"}]}"#).unwrap();
        assert_eq!(draft.claims[0].pointer, "source:episode-a/result:shared");
        assert_eq!(draft.claims[1].pointer, "source:episode-b/result:shared");
    }

    #[test]
    fn the_situated_fields_parse_and_a_word_outside_a_set_is_nothing() {
        use crate::appraisal_store::Bearing;
        let draft = parse_reply(
            r#"{"interpretation":"i","judgments":[{"goal":"task:a","bearing":"Obstructs"},{"goal":"task:b","bearing":"advances"},{"goal":"task:c","bearing":"none"},{"goal":"task:d","bearing":"sideways"}],"assumed":[{"state":"the file is current","check":"read its date"},"the server is up"],"implication":" Verify ","expectation_kind":"next-result"}"#,
        )
        .unwrap();
        let bearings: Vec<Bearing> = draft.judgments.iter().map(|j| j.bearing).collect();
        assert_eq!(
            bearings,
            [
                Bearing::Bad,
                Bearing::Good,
                Bearing::Neutral,
                Bearing::Unknown
            ]
        );
        assert_eq!(draft.assumed[0].check, "read its date");
        assert_eq!(
            (
                draft.assumed[1].state.as_str(),
                draft.assumed[1].check.as_str()
            ),
            ("the server is up", "")
        );
        assert_eq!(draft.implication, Some(Implication::Verify));
        assert_eq!(draft.expectation_kind, Some(ExpectationKind::NextResult));

        let none = parse_reply(r#"{"interpretation":"i","implication":"panic"}"#).unwrap();
        assert_eq!((none.implication, none.expectation_kind), (None, None));
        assert!(none.assumed.is_empty());
        assert!(matches!(
            parse_reply(r#"{"interpretation":"i","assumed":[3]}"#),
            Err(Malformed::Shape("assumed"))
        ));
    }

    #[test]
    fn failed_claims_are_checked_before_the_retained_cap_and_support_keeps_order() {
        let admission = admit_claim_indices(5, 2, |i| match i {
            0 | 4 => Err("quote_not_found".into()),
            _ => Ok(()),
        });
        assert_eq!(admission.retained, vec![1, 2]);
        assert_eq!(admission.grounding.offered, 5);
        assert_eq!(admission.grounding.dropped, 3);
        assert_eq!(admission.grounding.dropped_by["quote_not_found"], 2);
        assert_eq!(admission.grounding.dropped_by["over_cap"], 1);
        let mut clipped = false;
        assert_eq!(
            remap_support([2, 0, 1, 2, 4], &admission, 2, &mut clipped),
            vec![1, 0]
        );
        assert!(clipped, "duplicate support flags clipping");
        let mut clipped = false;
        assert_eq!(
            remap_support([0, 4, 2], &admission, 2, &mut clipped),
            vec![1]
        );
        assert!(!clipped, "dropped support is grounding loss, not clipping");
    }
    /// The model's own notes cost themselves and never the reply: a
    /// hypothesis written as an object, or the list written as a sentence,
    /// leaves the claims and judgments read. Two nightly appraisals were
    /// refused whole for `shape:goal_hypotheses` on 2026-12-13.
    #[test]
    fn a_hypothesis_or_lesson_that_is_no_string_costs_itself_not_the_reply() {
        let reply = |notes: &str| {
            format!(
                r#"{{"interpretation": "The run did its task.",
                    "judgments": [{{"goal": "task:t-1", "bearing": "advances", "because": [0]}}],
                    "claims": [{{"statement": "A draft was staged.", "pointer": "result:t1", "quote": "staged"}}],
                    {notes}}}"#
            )
        };
        let got = parse_reply(&reply(
            r#""goal_hypotheses": [{"goal": "task:t-1", "hypothesis": "Wants it short."}, "Wants a draft first.", 7],
               "lessons": "Stage before sending.""#,
        ))
        .expect("the reply is read");
        assert_eq!(got.goal_hypotheses, vec!["Wants a draft first."]);
        assert_eq!(got.lessons, vec!["Stage before sending."]);
        // The object and the number, counted.
        assert_eq!(got.unreadable_notes, 2);
        assert_eq!((got.judgments.len(), got.claims.len()), (1, 1));
        let got = parse_reply(&reply(
            r#""goal_hypotheses": {"task:t-1": "Wants it short."}, "lessons": null"#,
        ))
        .expect("the reply is read");
        assert!(got.goal_hypotheses.is_empty() && got.lessons.is_empty());
        // One for the value, however many notes it held: a floor.
        assert_eq!(got.unreadable_notes, 1);
        let got = parse_reply(&reply(r#""lessons": "  ""#)).expect("the reply is read");
        assert!(got.lessons.is_empty());
        assert_eq!(got.unreadable_notes, 0);
        assert_eq!((got.judgments.len(), got.claims.len()), (1, 1));
    }
}
