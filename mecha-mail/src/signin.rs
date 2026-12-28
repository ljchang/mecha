//! The harness asks for one short span of one mailbox. Count spam too,
//! since dropping it could leave an apparent single answer. A partial
//! reading, even of one part of the body, cannot prove uniqueness.

use crate::accounts::Provider;
use crate::types::{Email, MailError};
use crate::unified::{with_token, Account};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub(crate) const MAX: usize = 16;
const BODY: usize = 128 * 1024;

pub(crate) fn incomplete() -> MailError {
    MailError::ParseError("could not read all sign-in mail within the limits".into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Query {
    pub to: String,
    pub from: String,
    pub since: i64,
}

#[derive(Serialize)]
pub(crate) struct Message {
    id: String,
    from: String,
    received: i64,
    trusted: bool,
    why: Option<&'static str>,
    addressed: bool,
    text: String,
    links: Vec<String>,
}

pub(crate) async fn lookup(accounts: &[Account], params: &Value) -> Option<Value> {
    let q: Query = serde_json::from_value(params.clone()).ok()?;
    mecha_core::mail_rules::engine::parsed_address(&q.from)?;
    mecha_core::mail_rules::engine::parsed_address(&q.to)?;
    let mut found = accounts.iter().filter(|a| {
        a.address
            .as_deref()
            .is_some_and(|address| address.eq_ignore_ascii_case(&q.to))
    });
    let Some(a) = found.next() else {
        return Some(json!({"status":"no_account"}));
    };
    if found.next().is_some() || q.since < 0 {
        return None;
    }
    let q = &q;
    let messages = with_token(&a.manager, |token| async move {
        match a.provider {
            Provider::Google => {
                crate::google::gmail::GmailProvider::new(token)
                    .sign_in(q)
                    .await
            }
            Provider::Outlook => {
                crate::microsoft::graph_mail::OutlookProvider::new(token)
                    .sign_in(q)
                    .await
            }
        }
    })
    .await
    .ok()?;
    Some(json!({"status":"read","messages":messages}))
}

impl Query {
    pub(crate) fn candidate(
        &self,
        m: Email,
        provider: Provider,
    ) -> Result<Option<Message>, MailError> {
        let received = m.provider_arrival_at.ok_or_else(incomplete)?.timestamp();
        if received < self.since {
            return Ok(None);
        }
        if m.provider_id.is_empty() || m.provider_id.len() > 1024 || m.sender_known != Some(true) {
            return Err(incomplete());
        }
        if !m.from_address.eq_ignore_ascii_case(&self.from) {
            return Ok(None);
        }
        let addressed = matches!(m.to_addresses.as_slice(),[to] if to.eq_ignore_ascii_case(&self.to))
            && m.cc_addresses.is_empty()
            && m.bcc_addresses.is_empty()
            && (provider == Provider::Outlook
                || (m.recipients_complete == Some(true)
                    && m.headers.get("to").is_some_and(|v| v.len() == 1)));
        let spam = m
            .labels
            .iter()
            .any(|l| matches!(l.as_str(), "SPAM" | "TRASH"));
        let why = if spam || m.is_draft != Some(false) {
            Some("the message was in spam or trash, a draft, or missing folder information")
        } else if provider == Provider::Google && m.headers_complete != Some(true) {
            Some("the message headers were incomplete")
        } else {
            crate::authenticated::authenticated(
                &m.from_address,
                m.authentication_results.as_deref(),
                provider,
            )
            .err()
        };
        let (text, links) = if spam {
            Default::default()
        } else {
            content(&m.body_text, &m.body_html)?
        };
        Ok(Some(Message {
            id: m.provider_id,
            from: m.from_address,
            received,
            trusted: why.is_none(),
            why,
            addressed,
            text,
            links,
        }))
    }
}

fn content(plain: &str, html: &str) -> Result<(String, Vec<String>), MailError> {
    use html5ever::{parse_document, tendril::TendrilSink};
    use markup5ever_rcdom::{NodeData, RcDom};
    if plain.len() + html.len() > BODY {
        return Err(incomplete());
    }
    let mut text = plain.to_string();
    let mut links = Vec::new();
    for token in plain.split(|c: char| c.is_whitespace() || "<>\"".contains(c)) {
        let token = token
            .trim_start_matches(['(', '[', '\''])
            .trim_end_matches(['.', ',', ')', ']', '\'']);
        if token
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
            || token
                .get(..7)
                .is_some_and(|s| s.eq_ignore_ascii_case("http://"))
        {
            links.push(token.to_string());
        }
    }
    if !html.is_empty() {
        text.push('\n');
        let dom = parse_document(RcDom::default(), Default::default()).one(html);
        let mut stack = vec![(dom.document.clone(), 0)];
        while let Some((node, depth)) = stack.pop() {
            if depth > 128 {
                return Err(incomplete());
            }
            match &node.data {
                NodeData::Text { contents } => text.push_str(&contents.borrow()),
                NodeData::Element { name, attrs, .. } => match name.local.as_ref() {
                    "script" | "style" | "head" | "template" => continue,
                    "a" | "area" => {
                        for attr in attrs
                            .borrow()
                            .iter()
                            .filter(|a| a.name.local.as_ref() == "href")
                        {
                            links.push(attr.value.trim().to_owned());
                        }
                    }
                    "p" | "br" | "div" | "td" | "li" | "tr" => text.push('\n'),
                    _ => {}
                },
                _ => {}
            }
            stack.extend(
                node.children
                    .borrow()
                    .iter()
                    .rev()
                    .map(|child| (child.clone(), depth + 1)),
            );
        }
    }
    if text.len() > BODY || links.len() > 128 || links.iter().any(|v| v.len() > 8192) {
        return Err(incomplete());
    }
    Ok((text, links))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_destination_is_the_href_even_when_the_label_is_an_address() {
        let (text, links) = content("Visit <https://acme.example/in>",r#"<a href="https://acme.example/in?a=1&amp;b=2">https://other.example</a><p>12<b>34</b>56</p>"#).unwrap();
        assert!(text.contains("123456"));
        assert_eq!(
            links,
            ["https://acme.example/in", "https://acme.example/in?a=1&b=2"]
        );
        assert!(content(&"x".repeat(BODY + 1), "").is_err());
    }
}
