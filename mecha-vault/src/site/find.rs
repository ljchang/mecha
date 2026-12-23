//! What setting up a site needs to know, found by looking: the vault opens
//! the address the owner gave, in a browser that holds nothing, and says
//! where the sign-in is and what the pages asked for.
//!
//! - *Nothing of the owner's is there.* It is a private window of a profile
//!   no site has, no value is typed, and nothing is kept of it.
//! - *It may reach any public host*, since which ones is the question. The
//!   list of internal addresses stands, as it does for every site.
//! - *What it finds is a proposal.* The site decides what its pages ask
//!   for, so nothing here counts until the owner has read it and signed.

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::Result;
use serde::Serialize;
use tokio::time::Instant;

use super::signin::{Form, Reading, Values};
use super::view::{Seen, View};
use crate::enrolled::MAX_HOSTS;
use crate::HostPattern;

/// How long the sign-in is looked for.
const LOOKS: Duration = Duration::from_secs(20);
/// How long a page that was found goes on being watched for what it loads.
const SETTLES: Duration = Duration::from_secs(2);

/// What the form is filled in with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub name: String,
    /// The origin that asks for the name or the password. None when no page
    /// that does was found, and then it is the owner's to say.
    pub signs_in_at: Option<String>,
    pub hosts: Vec<String>,
    pub assets: Vec<String>,
    /// More hosts were asked for than a site may list.
    pub more: bool,
}

/// The part of a host that is one owner's, as near as its shape says.
/// Suffixes such as `co.uk` are known by their short second label.
fn own_labels(host: &str) -> usize {
    let labels: Vec<&str> = host.split('.').collect();
    let second = labels.len().checked_sub(2).map(|at| labels[at]);
    let country = labels.last().is_some_and(|l| l.len() == 2);
    let shared = [
        "co", "com", "org", "net", "ac", "gov", "edu", "ne", "or", "go",
    ];
    match second {
        Some(second) if country && shared.contains(&second) => 3,
        _ => 2,
    }
}

fn own(host: &str) -> Option<String> {
    let labels: Vec<&str> = host.split('.').collect();
    let from = labels.len().checked_sub(own_labels(host))?;
    Some(labels[from..].join("."))
}

/// `start` is the host the owner typed.
pub(crate) fn propose(start: &str, signs_in_at: Option<String>, seen: &Seen) -> Found {
    let domain = own(start);
    let under = |host: &str| {
        let domain = domain.as_deref()?;
        let front = host.strip_suffix(domain)?;
        (front.is_empty() || front.ends_with('.')).then_some(())
    };
    let good = |host: &&String| HostPattern::parse(host).is_ok();
    let mut hosts = BTreeSet::from([start.to_string()]);
    hosts.extend(seen.pages.iter().filter(good).cloned());
    let mut assets: BTreeSet<String> = seen.asked.iter().filter(good).cloned().collect();
    assets.retain(|host| !hosts.contains(host));
    // Two names under the site's own domain is a site that uses several:
    // after the sign-in there will be more. One is left as one, since a
    // domain may be shared by sites that are not each other's.
    let family = |all: &BTreeSet<String>| all.iter().filter(|h| under(h).is_some()).count();
    if let Some(domain) = domain.as_deref().filter(|_| family(&hosts) > 1) {
        let whole = |host: &String| under(host).is_some();
        hosts.retain(|h| h == start || h == domain || !whole(h));
        assets.retain(|h| !whole(h) || h == domain);
        hosts.insert(format!("*.{domain}"));
        assets.retain(|h| !hosts.contains(h));
    }
    let more = hosts.len() > MAX_HOSTS || assets.len() > MAX_HOSTS;
    let name = domain.as_deref().unwrap_or(start);
    Found {
        name: name.split('.').next().unwrap_or(name).to_string(),
        signs_in_at,
        hosts: hosts.into_iter().take(MAX_HOSTS).collect(),
        assets: assets.into_iter().take(MAX_HOSTS).collect(),
        more,
    }
}

/// Where the page asks who is signing in. While there is a link to the
/// sign-in still to follow, a lone address field may be anything's. With
/// none left it is taken for the sign-in, which many ask in two steps; a
/// newsletter's can be too, and the owner reads the address either way.
fn asks_at(reading: &Reading, arrived: bool) -> Option<&str> {
    let says = |f: &super::signin::Field, word: &str| f.autocomplete.split(' ').any(|w| w == word);
    let mut fields = reading.fields.iter();
    let sure = fields.find(|f| {
        (f.kind == "password" && !says(f, "new-password"))
            || says(f, "username")
            || says(f, "current-password")
    });
    let maybe = || {
        let name = |f: &&super::signin::Field| {
            let said = format!("{} {} {}", f.label, f.hint, f.name).to_lowercase();
            f.kind == "email" || ["email", "user", "login"].iter().any(|w| said.contains(w))
        };
        reading.fields.iter().find(name).filter(|_| arrived)
    };
    sure.or_else(maybe).map(|f| f.origin.as_str())
}

/// The link or button that leads to the sign-in, by the words everyone uses.
fn leads(reading: &Reading) -> Option<usize> {
    reading.presses.iter().position(|p| {
        let text = p.text.to_lowercase();
        let starts = ["log in", "login", "sign in", "signin"];
        text.len() < 30 && starts.iter().any(|s| text.starts_with(s)) && !text.contains(" with ")
    })
}

impl View {
    /// Looks for the sign-in, following one link to it, and says which
    /// origin asks. The caller has seen to it that nothing is held here.
    pub(crate) async fn find_sign_in(&self) -> Result<Option<String>> {
        let until = Instant::now() + LOOKS;
        let (mut last, mut followed) = (None, false);
        while Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let now = self.read_sign_in().await.ok();
            // Twice the same, so a page half made is not taken for one.
            let settled = now.filter(|now| {
                let same = last.as_ref() == Some(now);
                last = Some(now.clone());
                same
            });
            let Some(reading) = settled else { continue };
            let link = leads(&reading).filter(|_| !followed);
            if let Some(origin) = asks_at(&reading, link.is_none()) {
                tokio::time::sleep(SETTLES).await;
                return Ok(Some(origin.to_string()));
            }
            if link.is_some() {
                let press = Form {
                    press: link,
                    ..Form::default()
                };
                let nothing = Values {
                    origins: Vec::new(),
                    name: "",
                    password: None,
                    code: None,
                };
                followed = self.fill(&press, &nothing).await.is_ok();
                last = None;
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::super::signin::{Field, Press};
    use super::*;

    fn seen(pages: &[&str], asked: &[&str]) -> Seen {
        let set = |all: &[&str]| all.iter().map(|h| h.to_string()).collect();
        Seen {
            pages: set(pages),
            asked: set(asked),
        }
    }

    #[test]
    fn what_is_proposed_is_the_sites_own_and_no_shared_suffix() {
        let at = Some("https://auth.acme.example".to_string());
        let pages = ["app.acme.example", "auth.acme.example"];
        let asked = [
            "app.acme.example",
            "auth.acme.example",
            "api.acme.example",
            "cdn.other.example",
            "10.0.0.1",
        ];
        let found = propose("app.acme.example", at.clone(), &seen(&pages, &asked));
        assert_eq!(found.name, "acme");
        assert_eq!(found.signs_in_at, at);
        assert_eq!(found.hosts, ["*.acme.example", "app.acme.example"]);
        assert_eq!(found.assets, ["cdn.other.example"]);
        // One host stays one, whatever it is under.
        let one = seen(&["me.pages.example"], &["me.pages.example"]);
        assert_eq!(
            propose("me.pages.example", None, &one).hosts,
            ["me.pages.example"]
        );
        // Two sites under a shared suffix are not a family.
        let two = ["shop.co.uk", "login.pay.co.uk"];
        let found = propose("shop.co.uk", None, &seen(&two, &two));
        assert_eq!(found.hosts, ["login.pay.co.uk", "shop.co.uk"]);
        assert_eq!(found.name, "shop");
        for host in found.hosts.iter().chain(&found.assets) {
            HostPattern::parse(host).unwrap();
        }
    }

    #[test]
    fn a_newsletter_is_not_the_sign_in_and_a_link_leads_to_it() {
        let field = |kind: &str, label: &str, autocomplete: &str| Field {
            origin: "https://acme.example".into(),
            kind: kind.into(),
            label: label.into(),
            hint: String::new(),
            name: String::new(),
            autocomplete: autocomplete.into(),
        };
        let page = |fields: Vec<Field>, presses: &[&str]| Reading {
            title: String::new(),
            fields,
            presses: presses
                .iter()
                .map(|t| Press {
                    origin: String::new(),
                    text: t.to_string(),
                })
                .collect(),
        };
        let shop = page(
            vec![field("email", "Our newsletter", "email")],
            &["Sign in with Google", "Log in"],
        );
        assert_eq!((leads(&shop), asks_at(&shop, false)), (Some(1), None));
        let form = page(vec![field("text", "Username", "")], &["Next"]);
        assert_eq!(asks_at(&form, true), Some("https://acme.example"));
        let join = page(vec![field("password", "Choose one", "new-password")], &[]);
        assert_eq!(asks_at(&join, true), None);
        let sure = page(vec![field("password", "", "")], &["Log in"]);
        assert!(asks_at(&sure, false).is_some());
    }
}
