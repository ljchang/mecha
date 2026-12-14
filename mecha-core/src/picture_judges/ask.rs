//! How the battery's questions reach a model: one quarantined request per
//! question with the picture beside it (`QuarantinedPass::ask_about`).
//!
//! Two steps, so the model is held only while it is asked:
//!
//! 1. [`prepare`] is CPU work and holds nothing: the detector and ArcFace
//!    over the picture, the picture rendered once for all its questions,
//!    the layout against the picture an edit started from.
//! 2. [`questions`] asks. The caller brings the provider, and so the hold
//!    on the model, the wait for the owner and the router's switch are the
//!    caller's: machine policy, which a judge knows nothing of.
//!
//! **An answer that did not come is said, never counted as an answer.**
//! Each question's failure goes into the judgement's `errors` and its
//! `unanswered` count. Two of them are worded so a caller that keeps
//! readings can tell the model server's trouble from the picture's
//! ([`UNREACHED`], [`EMPTY`]).

use super::battery::{
    self as rj, Clause, Elsewhere, IdentityJudge, Judgement, PersonVerdict, Verdict,
};
use crate::provider::Provider;
use crate::quarantine::{QuarantinedPass, Shown};
use crate::scene::Scene;

/// How a question that never reached the judge is said in a judgement's
/// errors: the model server down or unreachable, as against a judge that
/// answered and could not be read. A caller that keeps readings tells the
/// two apart by it (`mecha imagelearn calibrate`).
pub const UNREACHED: &str = "the judge could not be reached";

/// How an empty answer is said: an HTTP 200 with nothing in it, which is the
/// model server's trouble and not the picture's.
pub const EMPTY: &str = "the judge's answer was empty";

/// One question, answered or not: the answer's text, or why there is none.
/// Private, so the only way in from outside is [`questions`], whose every
/// request is a quarantined one-shot.
async fn ask(
    provider: &dyn Provider,
    request: crate::message::CompletionRequest,
) -> std::result::Result<String, String> {
    let response = provider
        .complete(&request, None)
        .await
        .map_err(|e| format!("{UNREACHED} ({e:#})"))?;
    if response.stop_reason == crate::message::StopReason::Refusal {
        return Err("the judge refused".into());
    }
    let text = response.message.text();
    if text.trim().is_empty() {
        return Err(format!(
            "{EMPTY} (its thinking may have taken the allowance)"
        ));
    }
    Ok(text)
}

/// One question about one picture, answered or not.
async fn ask_of(
    provider: &dyn Provider,
    pass: &QuarantinedPass,
    picture: &Shown,
    question: &str,
) -> std::result::Result<String, String> {
    ask(provider, pass.ask_about(picture, question)).await
}

/// An answer read by `read`, or why there is no verdict: an answer it
/// could not read is said too, so "nothing answered" never reads as
/// "nothing to count".
fn verdict<T>(
    answer: std::result::Result<String, String>,
    read: fn(&str) -> Option<T>,
    j: &mut Judgement,
) -> Option<T> {
    let v = match answer {
        Ok(a) => {
            let v = read(&a);
            if v.is_none() {
                j.errors.push("an answer could not be read".into());
            }
            v
        }
        Err(e) => {
            j.errors.push(e);
            None
        }
    };
    j.unanswered += usize::from(v.is_none());
    v
}

/// A picture made ready for its questions ([`prepare`]): rendered for the
/// model once, with the picture it started from, each identified person's
/// crop, and the clauses its record gives.
pub struct Prepared {
    shown: Shown,
    shown_base: Option<Shown>,
    crops: Vec<(usize, Shown)>,
    clauses: Vec<Clause>,
    scene: Option<Scene>,
}

/// Everything about one picture that needs no model: its people as the
/// record lists them, its faces and identities (`faces`; `None` is a
/// machine without the detector, which is said), its layout against the
/// picture it started from (`base`), and the picture rendered for the
/// questions. What was found goes into `j`. `None` is a picture that
/// could not be shown, said in `j.errors`: nothing can be asked of it.
///
/// The detector and the rendering are CPU work: call it off the runtime.
pub fn prepare(
    faces: Option<&IdentityJudge>,
    j: &mut Judgement,
    bytes: &[u8],
    base: Option<&[u8]>,
    scene: Option<Scene>,
) -> Option<Prepared> {
    if let Some(s) = &scene {
        j.people_recorded = s.people_known.then_some(s.people.len());
    }
    let clauses = scene.as_ref().map(rj::clauses).unwrap_or_default();
    let seen = faces.map(|f| f.identify(bytes, scene.as_ref()));
    let shown = Shown::of(bytes);
    let shown_base = base.map(Shown::of);
    j.layout_similarity = base.and_then(|b| crate::imagegen::layout_similarity(b, bytes));
    let crops = match seen {
        Some(seen) => {
            j.faces = seen.faces;
            j.identities = seen.identities;
            j.errors.extend(seen.errors);
            seen.crops
        }
        None => {
            j.errors
                .push("the face detector is not installed, so faces were not judged".into());
            Vec::new()
        }
    };
    let shown = match shown {
        Ok(s) => s,
        Err(e) => {
            j.errors
                .push(format!("the picture could not be shown: {e:#}"));
            return None;
        }
    };
    let shown_base = match shown_base {
        Some(Ok(s)) => Some(s),
        Some(Err(e)) => {
            j.errors.push(format!(
                "the picture it started from could not be shown: {e:#}"
            ));
            None
        }
        None => None,
    };
    Some(Prepared {
        shown,
        shown_base,
        crops,
        clauses,
        scene,
    })
}

/// The battery's questions over one prepared picture: how many people,
/// every clause its record says it shows (of the picture, and of the
/// picture it started from), and each identified person's own clauses on
/// their own crop and on the others'. What was said goes into `j`.
pub async fn questions(
    provider: &dyn Provider,
    pass: &QuarantinedPass,
    picture: &Prepared,
    j: &mut Judgement,
) {
    let Prepared {
        shown,
        shown_base,
        crops,
        clauses,
        scene,
    } = picture;
    j.people_asked = verdict(
        ask_of(provider, pass, shown, rj::PEOPLE_QUESTION).await,
        rj::count,
        j,
    );
    for clause in clauses.iter().cloned() {
        let question = clause.question();
        let picture_says = verdict(
            ask_of(provider, pass, shown, &question).await,
            rj::yes_no,
            j,
        );
        let base_says = match shown_base {
            Some(b) => verdict(ask_of(provider, pass, b, &question).await, rj::yes_no, j),
            None => None,
        };
        j.clauses.push(Verdict {
            clause,
            picture: picture_says,
            base: base_says,
        });
    }
    // Each person's own clauses on their own crop, when they were
    // identified, and their doing and wearing on every other identified
    // person's crop, whether or not they were: drawn on the wrong person.
    // An unidentified subject has no crop of their own, and needs none for
    // the others' (review of #655).
    for clause in clauses.iter().cloned() {
        let Some(person) = clause.person else {
            continue;
        };
        let own_crop = crops.iter().find(|(p, _)| *p == person).map(|(_, c)| c);
        let others: Vec<&(usize, Shown)> = if clause.bleeds() {
            // Not of someone the record gives the same words: a yes there
            // is the record's own, not a bleed (review of #655).
            crops
                .iter()
                .filter(|(p, _)| {
                    *p != person && !scene.as_ref().is_some_and(|s| rj::shared(s, &clause, *p))
                })
                .collect()
        } else {
            Vec::new()
        };
        if own_crop.is_none() && others.is_empty() {
            continue;
        }
        let question = clause.crop_question();
        let own = match own_crop {
            Some(c) => verdict(ask_of(provider, pass, c, &question).await, rj::yes_no, j),
            None => None,
        };
        let mut elsewhere = Vec::new();
        for (p, other) in others {
            let shows = verdict(
                ask_of(provider, pass, other, &question).await,
                rj::yes_no,
                j,
            );
            elsewhere.push(Elsewhere { person: *p, shows });
        }
        j.person_clauses.push(PersonVerdict {
            clause,
            own,
            elsewhere,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{
        Block, CompletionRequest, CompletionResponse, Message, StopReason, Usage,
    };
    use crate::provider::StreamSink;
    use crate::scene::{Field, Origin, Setting};
    use std::sync::Mutex;

    /// A judge that answers each question from a script, in order: `Ok` is
    /// what it says, `Err` a server that could not be reached.
    struct Scripted(Mutex<Vec<std::result::Result<&'static str, &'static str>>>);

    #[async_trait::async_trait]
    impl Provider for Scripted {
        fn local(&self) -> bool {
            true
        }
        fn id(&self) -> &str {
            "scripted"
        }
        fn default_model(&self) -> &str {
            "scripted-1"
        }

        async fn complete(
            &self,
            _request: &CompletionRequest,
            _sink: Option<&StreamSink>,
        ) -> anyhow::Result<CompletionResponse> {
            let next = self.0.lock().unwrap().remove(0);
            match next {
                Ok(text) => Ok(CompletionResponse {
                    message: Message::assistant(vec![Block::text(text)]),
                    stop_reason: StopReason::EndTurn,
                    usage: Usage::default(),
                    refusal: None,
                    model: "scripted-1".into(),
                    malformed_tool_args: 0,
                }),
                Err(why) => Err(anyhow::anyhow!(why)),
            }
        }
    }

    /// A small grey picture: enough for the door's rendering.
    fn png() -> Vec<u8> {
        let img = image::RgbImage::from_pixel(64, 64, image::Rgb([120, 120, 120]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn a_scene_with_a_setting() -> Scene {
        Scene {
            setting: Some(Field {
                value: Setting::Words {
                    text: "a quiet harbour".into(),
                },
                origin: Origin::Clean,
            }),
            people_known: true,
            ..Scene::default()
        }
    }

    /// An empty or unreadable answer is said, never only counted as none.
    #[test]
    fn an_answer_with_no_verdict_is_said() {
        let mut j = Judgement::default();
        assert_eq!(verdict(Ok("Yes".into()), rj::yes_no, &mut j), Some(true));
        assert!(j.errors.is_empty());
        assert_eq!(verdict(Ok("maybe".into()), rj::yes_no, &mut j), None);
        assert_eq!(verdict(Err("empty".into()), rj::count, &mut j), None);
        assert_eq!(j.errors.len(), 2);
        assert_eq!(j.unanswered, 2, "counted for the summary as well as said");
    }

    /// With no detector the faces are not judged and that is said, and the
    /// record's people still reach the judgement: a machine without the
    /// weights never reads as a picture with no faces.
    #[test]
    fn a_machine_without_the_detector_says_so() {
        let mut j = Judgement::default();
        let ready = prepare(None, &mut j, &png(), None, Some(a_scene_with_a_setting()));
        assert!(ready.is_some());
        assert_eq!(j.faces, None);
        assert_eq!(j.people_recorded, Some(0));
        assert!(j.errors.iter().any(|e| e.contains("not installed")));
    }

    /// Bytes that are no picture cannot be asked about: said, and nothing
    /// is prepared.
    #[test]
    fn bytes_that_are_no_picture_are_not_prepared() {
        let mut j = Judgement::default();
        assert!(prepare(None, &mut j, b"not a picture", None, None).is_none());
        assert!(j.errors.iter().any(|e| e.contains("could not be shown")));
    }

    /// Each kind of silence keeps its own name, and none of them is an
    /// answer: an unreachable server, an empty reply and a reply that is
    /// not a count each leave the question unanswered.
    #[tokio::test]
    async fn an_answer_that_did_not_come_is_said_and_counted() {
        let pass = QuarantinedPass::new("a-model", 64);
        let mut j = Judgement::default();
        let ready = prepare(None, &mut j, &png(), None, Some(a_scene_with_a_setting())).unwrap();
        j.errors.clear();
        // The people count is unreachable; the setting's clause is empty.
        let judge = Scripted(Mutex::new(vec![Err("connection refused"), Ok("  ")]));
        questions(&judge, &pass, &ready, &mut j).await;
        assert_eq!(j.people_asked, None);
        assert_eq!(j.clauses.len(), 1);
        assert_eq!(j.clauses[0].picture, None);
        assert_eq!(j.unanswered, 2);
        assert!(j.errors[0].starts_with(UNREACHED), "{:?}", j.errors);
        assert!(j.errors[1].starts_with(EMPTY), "{:?}", j.errors);

        // Answered: a count and a yes are read, and nothing is unanswered.
        let mut j = Judgement::default();
        let judge = Scripted(Mutex::new(vec![Ok("2"), Ok("Yes.")]));
        questions(&judge, &pass, &ready, &mut j).await;
        assert_eq!(j.people_asked, Some(2));
        assert_eq!(j.clauses[0].picture, Some(true));
        assert_eq!(j.unanswered, 0);
        assert!(j.errors.is_empty());

        // An answer that is not a count is said as unreadable.
        let mut j = Judgement::default();
        let judge = Scripted(Mutex::new(vec![Ok("several, perhaps"), Ok("no")]));
        questions(&judge, &pass, &ready, &mut j).await;
        assert_eq!(j.people_asked, None);
        assert_eq!(j.clauses[0].picture, Some(false));
        assert_eq!(j.unanswered, 1);
        assert_eq!(j.errors, vec!["an answer could not be read".to_string()]);
    }
}
