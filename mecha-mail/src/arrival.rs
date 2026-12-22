//! Only the harness can request arrival metadata. Restrict the wire type
//! here, before a thread can cross the process boundary.
use crate::types::{DirectionEvidence, Email, MailError};
use chrono::{DateTime, Utc};
use serde_json::Value;

#[derive(serde::Serialize, Debug)]
pub(crate) struct Arrival {
    id: String,
    sender: String,
    received: DateTime<Utc>,
    automatic: bool,
}

pub(crate) fn arrivals(
    messages: &[Value],
    thread: &str,
    owner: &str,
    after: DateTime<Utc>,
    headers: impl Fn(&Value) -> &Value,
    parse: impl Fn(&Value) -> Email,
) -> Result<Vec<Arrival>, MailError> {
    let unknown = || MailError::ParseError("incomplete message metadata".into());
    if messages.is_empty() || owner.trim().is_empty() {
        return Err(unknown());
    }
    let mut rows = Vec::new();
    for raw in messages {
        let m = parse(raw);
        if m.thread_id.as_deref() != Some(thread) {
            return Err(unknown());
        }
        if m.is_draft.ok_or_else(unknown)? || m.direction_evidence == Some(DirectionEvidence::Sent)
        {
            continue;
        }
        let received = m.provider_arrival_at.ok_or_else(unknown)?;
        if received <= after {
            continue;
        }
        if m.sender_known != Some(true) || m.provider_id.is_empty() {
            return Err(unknown());
        }
        if m.from_address.trim().eq_ignore_ascii_case(owner.trim()) {
            continue;
        }
        let fields = headers(raw).as_array().ok_or_else(unknown)?;
        if fields.is_empty()
            || fields
                .iter()
                .any(|h| !h["name"].is_string() || !h["value"].is_string())
        {
            return Err(unknown());
        }
        let automatic = m.headers.iter().any(|(key, values)| match key.as_str() {
            "auto-submitted" => values.iter().any(|v| {
                !v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("no")
            }),
            "x-auto-response-suppress" => values
                .iter()
                .any(|v| !v.trim().eq_ignore_ascii_case("none")),
            "precedence" => values.iter().any(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "bulk" | "junk" | "list" | "auto_reply" | "auto-reply"
                )
            }),
            "x-autoreply" | "x-autorespond" | "x-ms-exchange-inbox-rules-loop" => true,
            _ => false,
        }) || raw["singleValueExtendedProperties"].as_array().is_some_and(
            |props| {
                props.iter().any(|p| {
                    let class = p["value"].as_str().unwrap_or("").to_ascii_lowercase();
                    class.contains("ooftemplate")
                        || class.contains("replytemplate")
                        || class.starts_with("report.")
                })
            },
        );
        rows.push(Arrival {
            id: m.provider_id,
            sender: m.from_address,
            received,
            automatic,
        });
    }
    Ok(rows)
}
