//! A site the owner enrolled: where its browser starts, what it may
//! reach, and whose account it must land in (docs/BROWSER-DESIGN.md §5).
//!
//! The whole of it is what the passkey signs, so nothing here is worked
//! out later from something the owner did not see. A model adds no site
//! and no host.

use crate::entry::{Digest, Handle, HostPattern, Invalid, Kind, Origin};
use serde::{Deserialize, Serialize};

/// The most hosts of each kind a site lists. A page with more is one the
/// owner cannot be said to have read.
pub const MAX_HOSTS: usize = 40;
const MAX_PATH: usize = 500;
const MAX_ACCOUNT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    /// The site's name, which is its entries' vendor: `acme` signs in with
    /// `acme/password`.
    pub name: String,
    /// Where its browser starts.
    pub start: Origin,
    /// The path there, with no search and no fragment.
    pub path: String,
    /// Its own hosts: a page may be opened there.
    pub hosts: Vec<HostPattern>,
    /// Hosts its pages fetch from, and none is ever opened. A content host
    /// a model could open is a question written to whoever runs it.
    pub assets: Vec<HostPattern>,
    /// The account a signed-in page must show.
    pub account: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed: Vec<crate::site::request::Allowed>,
}

impl Site {
    /// Whether the vault would keep this. Called on everything that comes
    /// in, since what is signed is what is stored.
    pub fn check(&self) -> Result<(), Invalid> {
        let no = |why: String| Err(Invalid(why));
        self.signs_in_with()?;
        if self.allowed.len() > crate::site::request::MAX_ALLOWED {
            return no("a site allows at most 40 kinds of request".into());
        }
        if !self.path.starts_with('/')
            || self.path.len() > MAX_PATH
            || !self.path.bytes().all(|b| b.is_ascii_graphic())
            || self.path.contains(['?', '#', '\\'])
        {
            return no(format!("{:?} is not a path on a site", self.path));
        }
        // The browser's proxy carries https on its own port and no other.
        if self.start.port() != 443 {
            return no("a site is reached on https's own port".into());
        }
        for (what, list) in [("hosts", &self.hosts), ("other hosts", &self.assets)] {
            if list.len() > MAX_HOSTS {
                return no(format!("a site lists at most {MAX_HOSTS} {what}"));
            }
            for (at, host) in list.iter().enumerate() {
                if list[..at].contains(host) {
                    return no(format!("{host} is listed twice"));
                }
                if matches!(host, HostPattern::Under(parent) if !parent.contains('.')) {
                    return no(format!("{host} is every site there is under that name"));
                }
            }
        }
        if !self.may_open(self.start.host()) {
            return no(format!(
                "the site starts at {}, which is not one of its hosts",
                self.start.host()
            ));
        }
        if let Some(both) = self.assets.iter().find(|a| self.hosts.contains(a)) {
            return no(format!("{both} is listed both ways"));
        }
        let account = self.account.trim();
        if account.is_empty()
            || account != self.account
            || account.chars().count() > MAX_ACCOUNT
            || account.contains(char::is_control)
        {
            return no("say which account the site shows when you are signed in".into());
        }
        Ok(())
    }

    /// The entry that signs in to it.
    pub fn signs_in_with(&self) -> Result<Handle, Invalid> {
        Handle::new(&self.name, Kind::Password)
    }

    /// Whether a page may be opened on this host.
    pub fn may_open(&self, host: &str) -> bool {
        self.hosts.iter().any(|h| h.matches(host))
    }

    /// Everything its browser may connect to.
    pub fn reaches(&self) -> Vec<HostPattern> {
        self.hosts.iter().chain(&self.assets).cloned().collect()
    }

    pub fn digest(&self) -> Digest {
        let mut record = b"mecha-vault site v1\0".to_vec();
        record.extend(serde_json::to_vec(self).expect("text and lists are JSON"));
        Digest::of(&record)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn acme() -> Site {
        let host = |s| HostPattern::parse(s).unwrap();
        Site {
            name: "acme".into(),
            start: Origin::parse("https://app.acme.example").unwrap(),
            path: "/billing".into(),
            hosts: vec![host("app.acme.example"), host("login.acme.example")],
            assets: vec![host("*.cdn.example")],
            account: "me@example.org".into(),
            allowed: Vec::new(),
        }
    }

    #[test]
    fn an_old_enrolment_still_has_the_bytes_the_vault_marked() {
        let old = r#"{"name":"acme","start":"https://app.acme.example","path":"/billing","hosts":["app.acme.example","login.acme.example"],"assets":["*.cdn.example"],"account":"me@acme.example"}"#;
        let mut site: Site = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&site).unwrap(), old);
        let before = site.digest();
        let write = crate::site::request::Write::read(
            &serde_json::json!({"method":"POST","url":"https://app.acme.example/list"}),
        )
        .unwrap();
        site.allowed = vec![write.kind().unwrap(); 40];
        site.check().unwrap();
        assert_ne!(before, site.digest());
        site.allowed.push(write.kind().unwrap());
        assert!(site.check().is_err());
    }

    #[test]
    fn a_site_opens_its_own_hosts_and_only_fetches_from_the_others() {
        let site = acme();
        site.check().unwrap();
        assert!(site.may_open("login.acme.example"));
        for not in ["img.cdn.example", "acme.example", "xapp.acme.example"] {
            assert!(!site.may_open(not), "{not}");
        }
        assert!(site.reaches().iter().any(|h| h.matches("img.cdn.example")));
        assert_eq!(site.signs_in_with().unwrap().to_string(), "acme/password");
    }

    #[test]
    fn what_a_site_cannot_be_is_refused() {
        let host = |s: &str| HostPattern::parse(s).unwrap();
        type Change = fn(&mut Site);
        let changes: [(&str, Change); 13] = [
            ("a name", |s| s.name = "Not A Name".into()),
            ("a start off the list", |s| {
                s.start = Origin::parse("https://elsewhere.example").unwrap()
            }),
            ("a start on an asset host", |s| {
                s.start = Origin::parse("https://img.cdn.example").unwrap()
            }),
            ("a port", |s| {
                s.start = Origin::parse("https://app.acme.example:8443").unwrap()
            }),
            ("a search", |s| s.path = "/billing?ticket=1".into()),
            ("no path", |s| s.path = "".into()),
            ("another host by its path", |s| {
                s.path = "/\\elsewhere".into()
            }),
            ("a space", |s| s.path = "/a b".into()),
            ("no hosts", |s| s.hosts.clear()),
            ("a host twice", |s| s.hosts.push(s.hosts[0].clone())),
            ("a host both ways", |s| s.assets.push(s.hosts[0].clone())),
            ("no account", |s| s.account = " ".into()),
            ("a line in the account", |s| s.account = "me\nyou".into()),
        ];
        for (what, change) in changes {
            let mut site = acme();
            change(&mut site);
            assert!(site.check().is_err(), "{what}");
        }
        let mut many = acme();
        many.assets = (0..=MAX_HOSTS)
            .map(|i| host(&format!("h{i}.example")))
            .collect();
        assert!(many.check().is_err());
    }

    /// Every field is what the owner signs, so every field changes it.
    #[test]
    fn a_site_changed_in_anything_is_another_site() {
        type Change = fn(&mut Site);
        let changes: [Change; 6] = [
            |s| s.name = "acme2".into(),
            |s| s.start = Origin::parse("https://login.acme.example").unwrap(),
            |s| s.path = "/".into(),
            |s| s.hosts.truncate(1),
            |s| s.hosts.push(s.assets.remove(0)),
            |s| s.account = "you@example.org".into(),
        ];
        for (at, change) in changes.iter().enumerate() {
            let mut site = acme();
            change(&mut site);
            assert_ne!(site.digest(), acme().digest(), "change {at}");
        }
        assert_eq!(acme().digest(), acme().digest());
    }
}
