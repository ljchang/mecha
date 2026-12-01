//! Write a new email from the owner's instruction: subject and body proposed
//! for the compose form, never staged and never sent from here.
//!
//! The pass is quarantined (`quarantine::QuarantinedPass`): no tools, no
//! history, and nothing read from the mailbox or the graph. What the model
//! sees is what the owner typed into the compose window — the instruction,
//! the recipient line, and any draft already in the boxes, so an
//! instruction to revise works on what is there rather than starting over. That keeps the pass off every
//! leg of the trifecta it could otherwise touch: there is no third-party text
//! in it unless the owner pasted some, and nothing it could do with that text
//! if they had.
//!
//! The answer goes back into the form for the owner to read and edit; staging
//! is still their *Stage it*, and release is still the outbox's. A model
//! proposing words for a box the owner then reviews is the reviewable object
//! being the thing itself.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

/// Above the local router's `--reasoning-budget` (4096) with room for the
/// email itself: below it a thinking model can spend the whole allowance and
/// answer HTTP 200 with nothing (`LLAMA-SERVER.md`).
pub const MAX_TOKENS: u32 = 8192;

/// What the compose window sends: the owner's typing, plus the names of
/// recipients they picked from the graph's suggestions. What protects the
/// pass is not that the text is clean — a pasted thread or a contact's name
/// could carry anything — but that it is quarantined: no tools, no history,
/// and its only output is two form fields the owner reads before staging.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WriteAsk {
    pub prompt: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
}

/// What goes back into the form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Written {
    pub subject: String,
    pub body: String,
}

pub fn frame() -> &'static str {
    "You write emails for the person you work for, from their instruction. \
     Write in their voice, first person, plainly and briefly — the length the \
     instruction calls for and no longer. Do not invent facts, dates, numbers, \
     names or commitments the instruction does not give; where one is needed \
     and missing, leave a bracketed placeholder like [date] for them to fill. \
     A relative date in the instruction (Friday, next week) is counted from \
     the date given at the top of the request. \
     Greet the recipient by first name when the recipient line gives one. \
     No signature block and no name under the sign-off: their mail client adds it. \
     The body is plain text; Markdown only for a list the content really is. \
     Answer with JSON only: {\"subject\": \"...\", \"body\": \"...\"}."
}

pub fn schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "subject": {"type": "string"},
            "body": {"type": "string"}
        },
        "required": ["subject", "body"],
        "additionalProperties": false
    })
}

/// The one user turn. A draft already in the boxes is offered for revision.
///
/// `today` is the owner's date in `[agent] timezone`, weekday included — the
/// pass has no clock, the instruction will say "by Friday", and a date
/// resolved in the wrong week is wrong in the way that reads as correct (the
/// classifier's reason for the same line). An email to someone else is the
/// worst artifact to get it wrong in (found in review of #931).
pub fn question(ask: &WriteAsk, today: &str) -> Result<String> {
    let prompt = ask.prompt.trim();
    if prompt.is_empty() {
        bail!("say what the email should say");
    }
    let mut q = format!("Today is {today}.\n");
    let to = ask.to.trim();
    if !to.is_empty() {
        q.push_str(&format!("Recipient: {to}\n"));
    }
    let (subject, body) = (ask.subject.trim(), ask.body.trim());
    if !subject.is_empty() || !body.is_empty() {
        q.push_str("\nThe draft so far — revise it as the instruction says:\n");
        if !subject.is_empty() {
            q.push_str(&format!("Subject: {subject}\n"));
        }
        if !body.is_empty() {
            q.push_str(&format!("{body}\n"));
        }
    }
    q.push_str(&format!("\nInstruction: {prompt}\n"));
    Ok(q)
}

/// Read the model's answer. A fenced block is unwrapped; an empty body is
/// refused by name, because the form would otherwise silently go blank —
/// and an empty answer is what a spent reasoning budget looks like.
pub fn parse(text: &str) -> Result<Written> {
    let t = text.trim();
    if t.is_empty() {
        bail!("the model answered with nothing (its reasoning may have used the whole allowance)");
    }
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .map(|rest| rest.trim_end().trim_end_matches("```").trim())
        .unwrap_or(t);
    // A model that talks before its JSON: take the outermost object.
    let t = match (t.find('{'), t.rfind('}')) {
        (Some(a), Some(b)) if b > a => &t[a..=b],
        _ => t,
    };
    let w: Written = serde_json::from_str(t)
        .context("the model's answer was not the subject/body JSON asked for")?;
    let w = Written {
        subject: w.subject.trim().to_string(),
        body: w.body.trim().to_string(),
    };
    if w.body.is_empty() {
        bail!("the model wrote an empty body");
    }
    Ok(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "Tuesday, 2026-12-01";

    #[test]
    fn the_question_opens_with_the_date() {
        let q = question(&ask("ask for the slides by Friday"), TODAY).unwrap();
        assert!(q.starts_with("Today is Tuesday, 2026-12-01.\n"), "{q}");
    }

    fn ask(prompt: &str) -> WriteAsk {
        WriteAsk {
            prompt: prompt.into(),
            ..Default::default()
        }
    }

    #[test]
    fn an_empty_instruction_is_refused() {
        assert!(question(&ask("  "), TODAY).is_err());
    }

    #[test]
    fn the_question_carries_recipient_draft_and_instruction_in_order() {
        let q = question(
            &WriteAsk {
                prompt: "trim the middle paragraph".into(),
                to: "Nadia Petrova <nadia@example.edu>".into(),
                subject: "Thursday".into(),
                body: "Hi Nadia, a long note.".into(),
            },
            TODAY,
        )
        .unwrap();
        let (r, d, i) = (
            q.find("Recipient: Nadia").unwrap(),
            q.find("Subject: Thursday").unwrap(),
            q.find("Instruction: trim the middle paragraph").unwrap(),
        );
        assert!(r < d && d < i, "{q}");
    }

    #[test]
    fn no_draft_means_no_revision_block() {
        let q = question(&ask("ask for the slides"), TODAY).unwrap();
        assert!(!q.contains("draft so far"), "{q}");
    }

    #[test]
    fn parse_reads_plain_fenced_and_chatty_json() {
        let want = Written {
            subject: "Slides".into(),
            body: "Hi — could you send them?".into(),
        };
        let plain = r#"{"subject": "Slides", "body": "Hi — could you send them?"}"#;
        assert_eq!(parse(plain).unwrap(), want);
        assert_eq!(parse(&format!("```json\n{plain}\n```")).unwrap(), want);
        assert_eq!(parse(&format!("Here you go:\n{plain}")).unwrap(), want);
    }

    #[test]
    fn parse_refuses_nothing_and_an_empty_body() {
        assert!(parse("").is_err());
        assert!(parse(r#"{"subject": "x", "body": "  "}"#).is_err());
        assert!(parse("Sure! I'd be happy to help.").is_err());
    }
}
