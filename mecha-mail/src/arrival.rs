//! Only the harness can request arrival metadata. Restrict the wire type
//! here, before a thread can cross the process boundary.
use crate::types::{DirectionEvidence, Email, MailError};
use chrono::{DateTime, Utc};
use serde_json::Value;

pub(crate) use mecha_core::wait::Arrival;

pub(crate) fn arrivals(
    messages: &[Value],
    thread: &str,
    owner: &str,
    after: DateTime<Utc>,
    parse: impl Fn(&Value) -> Email,
) -> Result<Vec<Arrival>, MailError> {
    let unknown = || MailError::ParseError("incomplete message metadata".into());
    if thread.trim().is_empty() || messages.is_empty() || owner.trim().is_empty() {
        return Err(unknown());
    }
    let mut rows = Vec::new();
    let mut anonymous = std::collections::BTreeMap::new();
    for raw in messages {
        let m = parse(raw);
        if m.thread_id.as_deref() != Some(thread) {
            return Err(unknown());
        }
        if m.is_draft == Some(true)
            || m.direction_evidence == Some(DirectionEvidence::Sent)
            || m.from_address.trim().eq_ignore_ascii_case(owner.trim())
            || m.provider_arrival_at.is_some_and(|at| at <= after)
        {
            continue;
        }
        // A bad neighbour must not suppress a real answer. Keep only an
        // opaque deduplication key for rows that cannot prove a match.
        let id = m.provider_id;
        let usable_id = mecha_core::wait::valid_mail_pointer(&id);
        let received = m.provider_arrival_at.filter(|_| {
            usable_id
                && m.is_draft == Some(false)
                && m.sender_known == Some(true)
                && !m.from_address.trim().is_empty()
        });
        let Some(received) = received else {
            let other_id = if usable_id {
                id
            } else {
                // No provider id. Preserve multiplicity across rescans
                // without carrying headers, display names or message text.
                use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
                use sha2::{Digest, Sha256};
                let fields = format!("{id:?}:{:?}:{:?}", m.provider_arrival_at, m.from_address);
                let key = URL_SAFE_NO_PAD.encode(Sha256::digest(fields));
                let n = anonymous.entry(key.clone()).or_insert(0usize);
                *n += 1;
                format!("unknown-{key}-{n}")
            };
            rows.push(Arrival::Other { other_id });
            continue;
        };
        // Graph sometimes omits the entire header collection. Keep the
        // Exchange class check independent, and use any well-formed fields.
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
        rows.push(Arrival::Message {
            id,
            sender: m.from_address,
            received,
            automatic,
        });
    }
    Ok(rows)
}
