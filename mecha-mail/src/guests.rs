//! The guests of an event the owner writes from their own page.
//!
//! The owner's form may name guests, and the invitation then goes from the
//! provider at once: the owner's own click on their own page is the review
//! an outbox card would ask for (`CALENDAR-DESIGN.md` §3.4, ruled
//! 2026-12-14). A model's invitation still stages.
//!
//! A change sends the whole list, as both providers take it. What each
//! guest already answered is kept by sending back the provider's own entry
//! for anyone who stays, and a bare address only for someone new.

use serde_json::{json, Value};

/// Guests one event may be given from the page.
pub const MAX: usize = 100;

/// The list as the request gave it, or why it is not one: addresses, each
/// once, none of them a thing no mailbox is.
pub fn parse(value: &Value) -> Result<Vec<String>, String> {
    let list = value
        .as_array()
        .ok_or("`attendees` is a list of addresses")?;
    if list.len() > MAX {
        return Err(format!("an event takes at most {MAX} guests from here"));
    }
    let mut out: Vec<String> = Vec::new();
    for entry in list {
        let address = entry
            .as_str()
            .map(str::trim)
            .ok_or("`attendees` is a list of addresses")?;
        let ok = address.len() <= 254
            && !address.chars().any(|c| c.is_whitespace() || c.is_control())
            && matches!(address.split_once('@'), Some((name, host))
                if !name.is_empty() && host.contains('.') && !host.contains('@')
                    && !host.starts_with('.') && !host.ends_with('.'));
        if !ok {
            return Err(format!("`{address}` is not an address"));
        }
        if !out.iter().any(|a| a.eq_ignore_ascii_case(address)) {
            out.push(address.to_string());
        }
    }
    Ok(out)
}

/// Google's `attendees` for a change to `list`: the event's own entry for
/// each guest who stays (their answer with it), `{email}` for a new one.
pub fn google_merge(event: &Value, list: &[String]) -> Value {
    let had = event["attendees"].as_array().cloned().unwrap_or_default();
    json!(list
        .iter()
        .map(|address| {
            had.iter()
                .find(|g| {
                    g["email"]
                        .as_str()
                        .is_some_and(|e| e.eq_ignore_ascii_case(address))
                })
                .cloned()
                .unwrap_or_else(|| json!({ "email": address }))
        })
        .collect::<Vec<_>>())
}

/// Graph's twin: the event's own entry, or a required guest by address.
pub fn graph_merge(event: &Value, list: &[String]) -> Value {
    let had = event["attendees"].as_array().cloned().unwrap_or_default();
    json!(list
        .iter()
        .map(|address| {
            had.iter()
                .find(|g| {
                    g["emailAddress"]["address"]
                        .as_str()
                        .is_some_and(|e| e.eq_ignore_ascii_case(address))
                })
                .cloned()
                .unwrap_or_else(
                    || json!({"emailAddress": {"address": address}, "type": "required"}),
                )
        })
        .collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guest_list_is_addresses_each_once() {
        let list = parse(&json!([
            " wen@lab.example.edu ",
            "WEN@lab.example.edu",
            "ito@example.org"
        ]))
        .unwrap();
        assert_eq!(list, ["wen@lab.example.edu", "ito@example.org"]);
        assert_eq!(parse(&json!([])).unwrap(), Vec::<String>::new());
        for bad in [
            json!("wen@lab.example.edu"),
            json!([7]),
            json!(["wen"]),
            json!(["wen@lab"]),
            json!(["wen @lab.example.edu"]),
            json!(["wen@lab.example.edu, ito@example.org"]),
            json!(["@example.org"]),
            json!(["a@b@example.org"]),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..=MAX).map(|n| format!("g{n}@example.org")).collect();
        assert!(parse(&json!(many)).unwrap_err().contains("at most"));
    }

    #[test]
    fn a_changed_list_keeps_what_a_guest_who_stays_answered() {
        let list = vec![
            "Wen@lab.example.edu".to_string(),
            "ito@example.org".to_string(),
        ];
        let google = json!({"attendees": [
            {"email": "wen@lab.example.edu", "responseStatus": "accepted"},
            {"email": "gone@example.org", "responseStatus": "declined"},
        ]});
        assert_eq!(
            google_merge(&google, &list),
            json!([{"email": "wen@lab.example.edu", "responseStatus": "accepted"}, {"email": "ito@example.org"}])
        );
        assert_eq!(google_merge(&json!({}), &[]), json!([]));
        let graph = json!({"attendees": [
            {"emailAddress": {"address": "wen@lab.example.edu", "name": "Wen"}, "type": "optional", "status": {"response": "accepted"}},
        ]});
        assert_eq!(
            graph_merge(&graph, &list),
            json!([
                {"emailAddress": {"address": "wen@lab.example.edu", "name": "Wen"}, "type": "optional", "status": {"response": "accepted"}},
                {"emailAddress": {"address": "ito@example.org"}, "type": "required"},
            ])
        );
    }
}
