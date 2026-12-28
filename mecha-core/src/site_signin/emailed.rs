//! Mail stays inside this call. Count every candidate before looking at
//! trust or contents. A second poll must confirm the same single message,
//! since two requests can reach the mailbox a few seconds apart.

use crate::config::{Config, McpServerConfig};
use crate::tool::effect::FirstParty;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;

mod value;

pub(crate) const METHOD: &str = "mecha/mail/sign-in";
const WINDOW: u64 = 100;
const INTERVAL: Duration = Duration::from_secs(5);
const EXPIRED: &str = "no single confirmed message within 100 seconds of the request";
const UNAVAILABLE: &str = "the operator's mail server could not read all the sign-in mail";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Wants {
    Code { length: u8, digits: bool },
    Link { host: String, path: String },
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Answer {
    NoAccount,
    Read { messages: Vec<Message> },
}

#[derive(Deserialize)]
struct Message {
    id: String,
    received: u64,
    from: String,
    trusted: bool,
    why: Option<String>,
    addressed: bool,
    text: String,
    links: Vec<String>,
}

pub(super) struct Secret(pub(super) String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

fn entry(config: &Config) -> Option<&McpServerConfig> {
    config
        .mcp
        .iter()
        .find(|s| s.from_operator && !s.disabled && FirstParty::of(s) == Some(FirstParty::Mail))
}

fn candidate(answer: Answer, from: &str, since: u64) -> Result<Option<Message>, &'static str> {
    let Answer::Read { messages } = answer else {
        return Err("no linked mailbox has the exact login address");
    };
    let mut found = messages.into_iter().filter(|m| {
        m.from.eq_ignore_ascii_case(from)
            && (since..since.saturating_add(WINDOW)).contains(&m.received)
    });
    let first = found.next();
    if found.next().is_some() {
        return Err("more than one message arrived from the sender");
    }
    Ok(first)
}

/// Whether an address is at the sender's domain, or above or below it.
fn same_sender(address: &str, from: &str) -> bool {
    let domain = |s: &str| s.rsplit('@').next().unwrap_or_default().to_lowercase();
    let (a, b) = (domain(address), domain(from));
    let within = |inner: &str, outer: &str| {
        outer.contains('.') && inner.strip_suffix(outer).is_some_and(|r| r.ends_with('.'))
    };
    a == b || within(&a, &b) || within(&b, &a)
}

fn extract(m: Message, to: &str, wants: &Wants) -> Result<Secret, &'static str> {
    if !m.trusted {
        let why = super::why::ALL
            .into_iter()
            .find(|w| m.why.as_deref() == Some(w));
        return Err(why.unwrap_or("the message was not trusted"));
    }
    if !m.addressed {
        return Err("the message was not addressed to the exact login");
    }
    // A vendor can send a real link for a different account to this inbox.
    // Its own addresses, as in a footer, name no account of the owner's.
    let addresses =
        regex::Regex::new(r"(?i)[a-z0-9.!#$%&'*+/=?^_~|-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)+").unwrap();
    if addresses
        .find_iter(&m.text)
        .any(|a| !a.as_str().eq_ignore_ascii_case(to) && !same_sender(a.as_str(), &m.from))
    {
        return Err("the message names another address");
    }
    let mut found = None;
    let mut consider = |value: &str| {
        if wants.accepts(value) {
            if found.as_deref().is_some_and(|v| v != value) {
                return Err("more than one distinct value fits the site's rule");
            }
            found = Some(value.to_owned());
        }
        Ok(())
    };
    match wants {
        Wants::Code { .. } => {
            for word in m.text.split(|c: char| !c.is_alphanumeric() && c != '_') {
                // Otherwise every word of that length is a second code.
                if word.contains(|c: char| c.is_ascii_digit()) {
                    consider(word)?;
                }
            }
        }
        Wants::Link { .. } => {
            for link in &m.links {
                consider(link)?;
            }
        }
    }
    found
        .map(Secret)
        .ok_or("nothing matched the site's code or link rule")
}

pub(super) async fn wait(
    config: &Config,
    since: u64,
    to: &str,
    from: &str,
    wants: &Wants,
) -> Result<Secret, &'static str> {
    let server = entry(config).ok_or("the operator's mail server is not connected")?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| EXPIRED)?;
    let elapsed = now.checked_sub(Duration::from_secs(since)).ok_or(EXPIRED)?;
    let left = Duration::from_secs(WINDOW)
        .checked_sub(elapsed)
        .ok_or(EXPIRED)?;
    if left <= INTERVAL {
        return Err(EXPIRED);
    }
    tokio::time::timeout(left, async {
        let sandbox = crate::sandbox::Sandbox::new(config.sandbox.clone());
        let client = crate::mcp::McpClient::connect(server, &sandbox, &std::env::temp_dir())
            .await
            .map_err(|_| "the operator's mail server is not connected")?;
        let mut seen = None;
        loop {
            let answer = client
                .harness_request(METHOD, json!({"to":to,"from":from,"since":since}))
                .await
                .map_err(|_| UNAVAILABLE)?;
            let answer = serde_json::from_value(answer).map_err(|_| UNAVAILABLE)?;
            match (seen.take(), candidate(answer, from, since)?) {
                (Some(id), Some(m)) if id == m.id => return extract(m, to, wants),
                (Some(_), _) => return Err("the single message changed between checks"),
                (None, Some(m)) if m.id.is_empty() => return Err(UNAVAILABLE),
                (None, Some(m)) => seen = Some(m.id),
                (None, None) => {}
            }
            tokio::time::sleep(INTERVAL).await;
        }
    })
    .await
    .map_err(|_| EXPIRED)?
}

#[cfg(test)]
mod tests {
    use super::*;
    const FROM: &str = "send@acme.example";
    const TO: &str = "owner@acme.example";
    const CODE: &str = "918372";
    const LINK: &str = "https://acme.example/login?ticket=canary";
    fn message() -> Message {
        Message {
            id: "one".into(),
            received: 123,
            from: FROM.into(),
            trusted: true,
            why: None,
            addressed: true,
            text: CODE.into(),
            links: vec![LINK.into()],
        }
    }
    fn code() -> Wants {
        Wants::Code {
            length: 6,
            digits: true,
        }
    }

    #[test]
    fn count_before_checking_trust_or_recipient() {
        let check = |messages| candidate(Answer::Read { messages }, FROM, 123);
        for t in [122, 223] {
            assert!(check(vec![Message {
                received: t,
                ..message()
            }])
            .unwrap()
            .is_none());
        }
        assert!(check(vec![Message {
            from: TO.into(),
            ..message()
        }])
        .unwrap()
        .is_none());
        assert!(check(vec![message()]).unwrap().is_some());
        assert!(check(vec![
            message(),
            Message {
                trusted: false,
                id: "two".into(),
                ..message()
            }
        ])
        .is_err());
        assert!(candidate(Answer::NoAccount, FROM, 123).is_err());
    }

    #[test]
    fn one_distinct_standalone_value_and_no_words_in_the_answer() {
        let check = |m| extract(m, TO, &code());
        assert_eq!(check(message()).unwrap().0, CODE);
        let link = Wants::Link {
            host: "acme.example".into(),
            path: "/login".into(),
        };
        let found = extract(message(), TO, &link).unwrap();
        assert_eq!(found.0, LINK);
        assert!(!format!("{found:?}").contains(LINK));
        assert!(!format!("{:?}", check(message())).contains(CODE));
        // The owner is told the mail server's own reason, and no other words.
        for (said, told) in super::super::why::ALL
            .into_iter()
            .map(|w| (w, w))
            .chain([("click here", "the message was not trusted")])
        {
            let m = Message {
                trusted: false,
                why: Some(said.into()),
                ..message()
            };
            assert_eq!(extract(m, TO, &link).err(), Some(told));
        }
        for bad in [
            Message {
                addressed: false,
                ..message()
            },
            Message {
                trusted: false,
                why: Some(format!("{LINK} {CODE}")),
                ..message()
            },
            Message {
                text: format!("a{CODE} {CODE}_ 0{CODE}"),
                ..message()
            },
            Message {
                text: format!("{CODE} 123456"),
                ..message()
            },
            Message {
                text: format!("{CODE} for other@else.example"),
                ..message()
            },
        ] {
            let error = check(bad).unwrap_err();
            assert!(!error.contains(CODE) && !error.contains(LINK));
        }
        for footer in ["help@acme.example", "help@mail.acme.example"] {
            let text = format!("{CODE}. Questions? {footer}");
            assert_eq!(check(Message { text, ..message() }).unwrap().0, CODE);
        }
        for other in ["a@notacme.example", "a@example"] {
            assert!(!same_sender(other, FROM));
        }
        let mixed = Wants::Code {
            length: 6,
            digits: false,
        };
        let text = "Please verify: use K7Q2MP before it lapses".to_string();
        let found = extract(Message { text, ..message() }, TO, &mixed);
        assert_eq!(found.unwrap().0, "K7Q2MP");
        assert!(check(Message {
            text: format!("{CODE}, {CODE}"),
            ..message()
        })
        .is_ok());
        assert!(extract(
            Message {
                links: vec![LINK.into(), format!("{LINK}2")],
                ..message()
            },
            TO,
            &link
        )
        .is_err());
    }

    #[test]
    fn a_project_cannot_supply_the_mailbox() {
        let mut config = Config::default();
        config.mcp.push(McpServerConfig {
            command: "mecha-mail".into(),
            from_operator: false,
            ..Default::default()
        });
        assert!(entry(&config).is_none());
        config.mcp[0].from_operator = true;
        assert!(entry(&config).is_some());
        config.mcp[0].disabled = true;
        assert!(entry(&config).is_none());
    }
}
