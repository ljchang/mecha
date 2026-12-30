//! What an entry is, apart from its value.
//!
//! Every type here refuses what it does not understand when it is parsed,
//! and is stored as the one string it was parsed from, so there is no
//! second spelling of an origin or a path for a check to miss.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A field of an entry that is not acceptable, in words for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(pub String);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Invalid {}

fn invalid<T>(why: impl Into<String>) -> Result<T, Invalid> {
    Err(Invalid(why.into()))
}

/// Implements `Serialize` and `Deserialize` through the type's one string
/// form, so what is on disk passes the same parser as what the owner types.
macro_rules! stored_as_its_string {
    ($t:ty) => {
        impl Serialize for $t {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                <$t>::parse(&s).map_err(serde::de::Error::custom)
            }
        }
    };
}

/// What kind of secret an entry holds, which decides how it may be used:
/// a password or a one-time-code seed is typed into a page, and a token or
/// a signing key goes on a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Password,
    TotpSeed,
    ApiToken,
    SigningKey,
}

impl Kind {
    pub const ALL: [Kind; 4] = [
        Kind::Password,
        Kind::TotpSeed,
        Kind::ApiToken,
        Kind::SigningKey,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Password => "password",
            Kind::TotpSeed => "totp_seed",
            Kind::ApiToken => "api_token",
            Kind::SigningKey => "signing_key",
        }
    }

    pub fn parse(s: &str) -> Result<Kind, Invalid> {
        Kind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| {
                Invalid(format!(
                    "{s:?} is not a kind of entry (password, totp_seed, api_token, signing_key)"
                ))
            })
    }

    /// True for a kind that goes on a request, and so lists the requests
    /// it is for.
    pub fn is_attached(self) -> bool {
        matches!(self, Kind::ApiToken | Kind::SigningKey)
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

stored_as_its_string!(Kind);

/// An entry's name, `<vendor>/<kind>`. One vendor has at most one entry of
/// each kind.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Handle {
    vendor: String,
    kind: Kind,
}

impl Handle {
    pub fn new(vendor: &str, kind: Kind) -> Result<Handle, Invalid> {
        let ok = !vendor.is_empty()
            && vendor.len() <= 63
            && vendor
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !vendor.starts_with('-')
            && !vendor.ends_with('-');
        if !ok {
            return invalid(format!(
                "{vendor:?} is not a vendor name: lowercase letters, digits and hyphens, at most 63"
            ));
        }
        Ok(Handle {
            vendor: vendor.to_string(),
            kind,
        })
    }

    pub fn parse(s: &str) -> Result<Handle, Invalid> {
        let Some((vendor, kind)) = s.split_once('/') else {
            return invalid(format!("{s:?} is not a handle: it is <vendor>/<kind>"));
        };
        Handle::new(vendor, Kind::parse(kind)?)
    }

    pub fn vendor(&self) -> &str {
        &self.vendor
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The stem of this entry's files. A vendor name has no dot and no
    /// slash, so the stem names one entry and stays in the directory.
    pub(crate) fn file_stem(&self) -> String {
        format!("{}.{}", self.vendor, self.kind)
    }
}

impl fmt::Display for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.vendor, self.kind)
    }
}

stored_as_its_string!(Handle);

/// A host by name. Never an address: the vault resolves a name itself and
/// vets every answer, and an entry that named an address would skip that.
fn check_host(host: &str) -> Result<(), Invalid> {
    let labels: Vec<&str> = host.split('.').collect();
    let label_ok = |l: &&str| {
        !l.is_empty()
            && l.len() <= 63
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    if host.len() > 253 || labels.len() < 2 || !labels.iter().all(label_ok) {
        return invalid(format!(
            "{host:?} is not a host name: lowercase labels joined by dots, at least two"
        ));
    }
    // A last label of digits is how an IPv4 address reads, in any of its
    // short spellings (`127.1`).
    if labels
        .last()
        .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()))
    {
        return invalid(format!("{host:?} is an address, and an entry names a host"));
    }
    Ok(())
}

/// Where an entry may be used: `https`, a host by name, and a port.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Origin {
    host: String,
    port: u16,
}

impl Origin {
    pub fn parse(s: &str) -> Result<Origin, Invalid> {
        let Some(rest) = s.strip_prefix("https://") else {
            return invalid(format!("{s:?} is not an origin: it starts with https://"));
        };
        let (host, port) = match rest.split_once(':') {
            None => (rest, 443),
            Some((host, port)) => {
                // `parse::<u16>` takes a leading `+`, which would be a
                // second spelling of one port.
                let digits = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
                match port.parse::<u16>() {
                    Ok(p) if digits && p != 0 && !port.starts_with('0') => (host, p),
                    _ => return invalid(format!("{s:?} has a port that is not a port")),
                }
            }
        };
        check_host(host)?;
        Ok(Origin {
            host: host.to_string(),
            port,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.port == 443 {
            write!(f, "https://{}", self.host)
        } else {
            write!(f, "https://{}:{}", self.host, self.port)
        }
    }
}

stored_as_its_string!(Origin);

/// A host a redirect or a returned link may lead to: one name, or every
/// name under one (`*.files.example.com`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HostPattern {
    Exact(String),
    Under(String),
}

impl HostPattern {
    pub fn parse(s: &str) -> Result<HostPattern, Invalid> {
        match s.strip_prefix("*.") {
            Some(parent) => {
                check_host(parent)?;
                Ok(HostPattern::Under(parent.to_string()))
            }
            None => {
                check_host(s)?;
                Ok(HostPattern::Exact(s.to_string()))
            }
        }
    }

    /// `host` is compared as given. A caller lowercases it first, as the
    /// parsers here require of everything they store.
    pub fn matches(&self, host: &str) -> bool {
        match self {
            HostPattern::Exact(name) => host == name,
            HostPattern::Under(parent) => host
                .strip_suffix(parent.as_str())
                .and_then(|front| front.strip_suffix('.'))
                .is_some_and(|front| !front.is_empty()),
        }
    }
}

impl fmt::Display for HostPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostPattern::Exact(name) => f.write_str(name),
            HostPattern::Under(parent) => write!(f, "*.{parent}"),
        }
    }
}

stored_as_its_string!(HostPattern);

/// How a token goes on a request: which header, and what stands in front
/// of it. Fixed when the entry is made, like where it may go.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Carried {
    /// `Authorization: Bearer <value>`.
    Bearer,
    /// `Authorization: Token <value>`, as some APIs spell it.
    Token,
    /// `<name>: <value>`, for an API with a header of its own.
    Header(String),
    /// An OAuth client secret. It is posted to this one path on the
    /// entry's host, and to nothing else, for a pass that lasts minutes;
    /// the pass goes on the entry's requests as `Authorization: Bearer`.
    Traded(String),
}

/// Headers an entry may not name as its own. Each either decides where a
/// request goes or how it is framed, or is one the vault sets itself.
const NOT_A_KEY_HEADER: [&str; 12] = [
    "accept",
    "authorization",
    "connection",
    "content-length",
    "content-type",
    "cookie",
    "host",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "user-agent",
];

/// Whether a header is an API's own: one a key may go in, or a definition
/// may send a fixed value in.
pub(crate) fn own_header(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !NOT_A_KEY_HEADER.contains(&name)
        && !name.starts_with("proxy-")
        && !name.starts_with("sec-")
}

impl Carried {
    pub fn parse(s: &str) -> Result<Carried, Invalid> {
        if s == "bearer" {
            return Ok(Carried::Bearer);
        }
        if s == "token" {
            return Ok(Carried::Token);
        }
        if let Some(path) = s.strip_prefix("traded:") {
            // One literal path: a sealed value has one place to go.
            let literal = path.len() > 1 && !path.contains('*');
            if !literal || PathPattern::parse(path).is_err() {
                return invalid(format!(
                    "{path:?} is not where a secret is traded: one path, with no `*`"
                ));
            }
            return Ok(Carried::Traded(path.to_string()));
        }
        let name = s.strip_prefix("header:").unwrap_or_default();
        let ok = own_header(name);
        if !ok {
            return invalid(format!(
                "{s:?} is not how a token is carried: `bearer`, `token`, `header:<name>` in \
                 lowercase, or `traded:<path>`"
            ));
        }
        Ok(Carried::Header(name.to_string()))
    }

    /// The header's name, in lowercase. For a traded secret, the one its
    /// pass goes in.
    pub fn header(&self) -> &str {
        match self {
            Carried::Bearer | Carried::Token | Carried::Traded(_) => "authorization",
            Carried::Header(name) => name,
        }
    }

    /// What stands in front of the value.
    pub fn prefix(&self) -> &'static str {
        match self {
            Carried::Bearer | Carried::Traded(_) => "Bearer ",
            Carried::Token => "Token ",
            Carried::Header(_) => "",
        }
    }
}

impl fmt::Display for Carried {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Carried::Bearer => f.write_str("bearer"),
            Carried::Token => f.write_str("token"),
            Carried::Header(name) => write!(f, "header:{name}"),
            Carried::Traded(path) => write!(f, "traded:{path}"),
        }
    }
}

stored_as_its_string!(Carried);

/// The methods an entry may list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Method {
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub const ALL: [Method; 6] = [
        Method::Get,
        Method::Head,
        Method::Post,
        Method::Put,
        Method::Patch,
        Method::Delete,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }

    pub fn parse(s: &str) -> Result<Method, Invalid> {
        Method::ALL
            .into_iter()
            .find(|m| m.as_str() == s)
            .ok_or_else(|| Invalid(format!("{s:?} is not a method an entry can list")))
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

stored_as_its_string!(Method);

/// The most an entry lists of anything: origins, requests, the query keys
/// of one request, redirect hosts. With the length each may have, it is
/// also what keeps an entry's file far under the size the store reads.
const MAX_LISTED: usize = 32;

/// The characters a path segment or a query value may be made of. There is
/// no `%` here on purpose: an encoded slash or dot is a second spelling of
/// a path, and a request that needs one is not one an entry can list.
fn plain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-')
}

/// Splits a path into segments under the one rule both a pattern and a
/// request are read by. One slash may end a path, as some APIs' do, and is
/// then an empty last segment: `/a/` and `/a` are two paths. `None` for
/// anything else: no leading slash, an empty segment before the end
/// (`//`), `.` or `..`, or a character outside [`plain`].
fn segments(path: &str) -> Option<Vec<&str>> {
    let rest = path.strip_prefix('/')?;
    if rest.is_empty() {
        return Some(Vec::new());
    }
    let (rest, ends) = match rest.strip_suffix('/') {
        Some(rest) => (rest, Some("")),
        None => (rest, None),
    };
    let mut found: Vec<&str> = rest
        .split('/')
        .map(|seg| {
            let ok = !seg.is_empty()
                && seg != "."
                && seg != ".."
                && (seg == "*" || seg.bytes().all(plain));
            ok.then_some(seg)
        })
        .collect::<Option<_>>()?;
    found.extend(ends);
    Some(found)
}

/// A path an entry lists. A segment is literal, or `*` for any one
/// segment; nothing matches more than one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PathPattern(String);

impl PathPattern {
    pub fn parse(s: &str) -> Result<PathPattern, Invalid> {
        if s.len() > 512 || segments(s).is_none() {
            return invalid(format!(
                "{s:?} is not a path an entry can list: plain segments after a slash, `*` for any one"
            ));
        }
        Ok(PathPattern(s.to_string()))
    }

    pub fn matches(&self, path: &str) -> bool {
        let (Some(want), Some(got)) = (segments(&self.0), segments(path)) else {
            return false;
        };
        want.len() == got.len()
            && want
                .iter()
                .zip(&got)
                // A request's own `*` is not a wildcard; it is a segment
                // no literal equals, and it matches only a pattern's `*`.
                .all(|(w, g)| w == g || (*w == "*" && !g.is_empty()))
    }
}

impl fmt::Display for PathPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

stored_as_its_string!(PathPattern);

/// One request an attached entry is for: a method, a path, and the query
/// keys that request may carry.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Use {
    pub method: Method,
    pub path: PathPattern,
    /// Query keys the request may carry, each at most once. Empty means
    /// the request carries no query at all.
    #[serde(default)]
    pub query: Vec<String>,
}

impl Use {
    pub fn new(method: Method, path: &str, query: &[&str]) -> Result<Use, Invalid> {
        let mut keys: Vec<String> = query.iter().map(|k| k.to_string()).collect();
        keys.sort();
        keys.dedup();
        let made = Use {
            method,
            path: PathPattern::parse(path)?,
            query: keys,
        };
        made.check()?;
        Ok(made)
    }

    fn check(&self) -> Result<(), Invalid> {
        if self.query.len() > MAX_LISTED {
            return invalid(format!("a request lists at most {MAX_LISTED} query keys"));
        }
        for key in &self.query {
            if key.is_empty() || key.len() > 64 || !key.bytes().all(plain) {
                return invalid(format!("{key:?} is not a query key an entry can list"));
            }
        }
        if !self.query.windows(2).all(|w| w[0] < w[1]) {
            return invalid("an entry's query keys are sorted and listed once");
        }
        Ok(())
    }

    /// Whether this use covers a request. `target` is what a caller
    /// supplies: a path and, after a `?`, a query. Never a host.
    pub fn admits(&self, method: Method, target: &str) -> bool {
        let (path, query) = match target.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (target, None),
        };
        if method != self.method || !self.path.matches(path) {
            return false;
        }
        let Some(query) = query else {
            return true;
        };
        let mut seen: Vec<&str> = Vec::new();
        for pair in query.split('&') {
            // `key=value`, and only that: `?page` and `?page=` would be
            // two spellings of one request.
            let Some((key, value)) = pair.split_once('=') else {
                return false;
            };
            let listed = self.query.iter().any(|k| k == key);
            if !listed || seen.contains(&key) || !value.bytes().all(plain) {
                return false;
            }
            seen.push(key);
        }
        true
    }
}

impl Use {
    /// The form the owner types and a listing prints: `GET /v2/invoices`,
    /// or `GET /v2/invoices?page&per_page` with the query keys it may
    /// carry.
    pub fn parse(s: &str) -> Result<Use, Invalid> {
        let Some((method, target)) = s.split_once(' ') else {
            return invalid(format!(
                "{s:?} is not a request: it is a method, a space and a path"
            ));
        };
        let (path, keys) = match target.split_once('?') {
            Some((path, keys)) => (path, keys.split('&').collect::<Vec<_>>()),
            None => (target, Vec::new()),
        };
        Use::new(Method::parse(method)?, path, &keys)
    }
}

impl fmt::Display for Use {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.method, self.path)?;
        if !self.query.is_empty() {
            write!(f, "?{}", self.query.join("&"))?;
        }
        Ok(())
    }
}

/// The same parser, for a command line.
macro_rules! parsed_from_str {
    ($($t:ty),*) => {$(
        impl std::str::FromStr for $t {
            type Err = Invalid;
            fn from_str(s: &str) -> Result<Self, Invalid> {
                <$t>::parse(s)
            }
        }
    )*};
}

parsed_from_str!(Handle, Origin, HostPattern, Use, Carried);

/// Thirty-two bytes that stand for something larger: an entry's binding,
/// or the definition an approval was given for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Digest(pub [u8; 32]);

impl Digest {
    pub fn of(bytes: &[u8]) -> Digest {
        let mut out = [0u8; 32];
        out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
        Digest(out)
    }

    pub fn parse(s: &str) -> Result<Digest, Invalid> {
        match crate::from_hex(s).map(<[u8; 32]>::try_from) {
            Some(Ok(bytes)) => Ok(Digest(bytes)),
            _ => invalid("a digest is 64 lowercase hex digits"),
        }
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::to_hex(&self.0))
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Digest({self})")
    }
}

stored_as_its_string!(Digest);

/// Made at random when an entry is added, and never again for that handle:
/// what tells the entry an approval was given for from one made later with
/// the same name, account and origins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntryId(pub(crate) [u8; 16]);

impl EntryId {
    pub fn parse(s: &str) -> Result<EntryId, Invalid> {
        match crate::from_hex(s).map(<[u8; 16]>::try_from) {
            Some(Ok(bytes)) => Ok(EntryId(bytes)),
            _ => invalid("an entry's id is 32 lowercase hex digits"),
        }
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::to_hex(&self.0))
    }
}

stored_as_its_string!(EntryId);

/// What the owner states when adding an entry. Everything but the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewEntry {
    pub handle: Handle,
    /// The account the secret belongs to. A password has one; a token may.
    pub username: Option<String>,
    pub origins: Vec<Origin>,
    /// For a token or a signing key: the requests it may be attached to.
    pub uses: Vec<Use>,
    /// For a token or a signing key: other hosts a redirect or a returned
    /// link may lead to, taken once, as a `GET`, with nothing attached.
    pub hops: Vec<HostPattern>,
    /// For a token: how it goes on a request.
    #[serde(default)]
    pub carried: Option<Carried>,
}

impl NewEntry {
    /// Whether the store would take this as an entry. The command asks
    /// before the owner types a value for something that will be refused.
    pub fn check(&self) -> Result<(), Invalid> {
        Entry::make(self.clone(), EntryId([0; 16]), 0).map(drop)
    }
}

/// An entry as stored: what the owner stated, an id and a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: EntryId,
    pub handle: Handle,
    pub username: Option<String>,
    pub origins: Vec<Origin>,
    pub uses: Vec<Use>,
    pub hops: Vec<HostPattern>,
    #[serde(default)]
    pub carried: Option<Carried>,
    /// Seconds since the epoch.
    pub added: u64,
}

impl Entry {
    /// Builds the entry a [`NewEntry`] asks for, or says what is wrong
    /// with it. Lists are sorted and listed once, so one entry has one
    /// binding however its fields were typed.
    pub(crate) fn make(new: NewEntry, id: EntryId, added: u64) -> Result<Entry, Invalid> {
        let NewEntry {
            handle,
            username,
            mut origins,
            mut uses,
            mut hops,
            carried,
        } = new;
        origins.sort();
        origins.dedup();
        uses.sort();
        uses.dedup();
        hops.sort();
        hops.dedup();
        let entry = Entry {
            id,
            handle,
            username,
            origins,
            uses,
            hops,
            carried,
            added,
        };
        entry.check()?;
        Ok(entry)
    }

    /// The rules an entry meets, run when one is made and again on every
    /// load, since a file can be edited and the types alone cannot say
    /// that a password lists no requests.
    pub(crate) fn check(&self) -> Result<(), Invalid> {
        let kind = self.handle.kind();
        if let Some(name) = &self.username {
            if name.is_empty() || name.chars().count() > 254 || name.chars().any(char::is_control) {
                return invalid("an account name is 1 to 254 characters with no control character");
            }
        }
        if kind == Kind::Password && self.username.is_none() {
            return invalid("a password belongs to an account, so its entry names one");
        }
        if self.origins.is_empty() {
            return invalid("an entry names at least one origin it may be used at");
        }
        for u in &self.uses {
            u.check()?;
        }
        if self.origins.len() > MAX_LISTED
            || self.uses.len() > MAX_LISTED
            || self.hops.len() > MAX_LISTED
        {
            return invalid(format!("an entry lists at most {MAX_LISTED} of anything"));
        }
        let sorted_once = self.origins.windows(2).all(|w| w[0] < w[1])
            && self.uses.windows(2).all(|w| w[0] < w[1])
            && self.hops.windows(2).all(|w| w[0] < w[1]);
        if !sorted_once {
            return invalid("an entry's lists are sorted and name each thing once");
        }
        if kind.is_attached() {
            if self.origins.len() != 1 {
                return invalid(format!(
                    "a {kind} goes to one host, so its entry names one origin"
                ));
            }
            if self.uses.is_empty() {
                return invalid(format!(
                    "a {kind} with no request listed could be used for nothing, or for anything"
                ));
            }
            // A signing key is not carried at all; the request is signed.
            if (kind == Kind::ApiToken) != self.carried.is_some() {
                return invalid(match kind {
                    Kind::ApiToken => "a token's entry says how it is carried: bearer, or a header",
                    _ => "a signing key signs a request and is carried in no header",
                });
            }
        } else if !self.uses.is_empty() || !self.hops.is_empty() || self.carried.is_some() {
            return invalid(format!(
                "a {kind} is typed into a page and never sent on a request, so it lists none"
            ));
        }
        Ok(())
    }

    /// The first use that covers a request, if one does.
    pub fn admits(&self, method: Method, target: &str) -> bool {
        self.uses.iter().any(|u| u.admits(method, target))
    }

    /// A digest of everything about this entry that is fixed when it is
    /// made. The value is sealed against it and an approval records it, so
    /// neither survives a change to any field here.
    ///
    /// Every field is written with its length in front, so no two entries
    /// share a digest by one field's end reading as the next one's start.
    pub fn binding(&self) -> Digest {
        fn put(buf: &mut Vec<u8>, field: &[u8]) {
            buf.extend_from_slice(&(field.len() as u64).to_be_bytes());
            buf.extend_from_slice(field);
        }
        fn count(buf: &mut Vec<u8>, n: usize) {
            buf.extend_from_slice(&(n as u64).to_be_bytes());
        }
        let mut buf = Vec::new();
        put(&mut buf, b"mecha-vault entry v1");
        put(&mut buf, &self.id.0);
        put(&mut buf, self.handle.to_string().as_bytes());
        match &self.username {
            None => buf.push(0),
            Some(name) => {
                buf.push(1);
                put(&mut buf, name.as_bytes());
            }
        }
        count(&mut buf, self.origins.len());
        for origin in &self.origins {
            put(&mut buf, origin.to_string().as_bytes());
        }
        count(&mut buf, self.uses.len());
        for u in &self.uses {
            put(&mut buf, u.method.as_str().as_bytes());
            put(&mut buf, u.path.to_string().as_bytes());
            count(&mut buf, u.query.len());
            for key in &u.query {
                put(&mut buf, key.as_bytes());
            }
        }
        count(&mut buf, self.hops.len());
        for hop in &self.hops {
            put(&mut buf, hop.to_string().as_bytes());
        }
        match &self.carried {
            None => buf.push(0),
            Some(carried) => {
                buf.push(1);
                put(&mut buf, carried.to_string().as_bytes());
            }
        }
        buf.extend_from_slice(&self.added.to_be_bytes());
        Digest::of(&buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_is_a_vendor_and_a_kind_and_nothing_else() {
        let h = Handle::parse("acme-cloud/api_token").unwrap();
        assert_eq!(h.vendor(), "acme-cloud");
        assert_eq!(h.kind(), Kind::ApiToken);
        assert_eq!(h.to_string(), "acme-cloud/api_token");
        for bad in [
            "acme",
            "acme/",
            "/password",
            "acme/secret",
            "Acme/password",
            "ac.me/password",
            "../x/password",
            "acme/password/extra",
            "-acme/password",
            "acme-/password",
            "",
        ] {
            assert!(Handle::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_origin_is_https_to_a_name_and_has_one_spelling() {
        let o = Origin::parse("https://api.example.com").unwrap();
        assert_eq!((o.host(), o.port()), ("api.example.com", 443));
        assert_eq!(o.to_string(), "https://api.example.com");
        assert_eq!(
            Origin::parse("https://api.example.com:8443")
                .unwrap()
                .to_string(),
            "https://api.example.com:8443"
        );
        for bad in [
            "http://api.example.com",
            "api.example.com",
            "https://api.example.com/",
            "https://api.example.com/v2",
            "https://user@api.example.com",
            "https://API.example.com",
            "https://api.example.com.",
            "https://localhost",
            "https://127.0.0.1",
            "https://127.1",
            "https://[::1]",
            "https://2130706433",
            "https://api.example.com:0",
            "https://api.example.com:+443",
            "https://api.example.com:0443",
            "https://api.example.com:99999",
            "https://api.example.com:",
            "https://api..example.com",
            "https://-api.example.com",
            "https://*.example.com",
        ] {
            assert!(Origin::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_host_pattern_matches_one_name_or_the_names_under_one() {
        let exact = HostPattern::parse("files.example.com").unwrap();
        assert!(exact.matches("files.example.com"));
        assert!(!exact.matches("a.files.example.com"));
        assert!(!exact.matches("xfiles.example.com"));

        let under = HostPattern::parse("*.files.example.com").unwrap();
        assert!(under.matches("eu.files.example.com"));
        assert!(under.matches("a.b.files.example.com"));
        // The parent itself is not under itself, and a name that only ends
        // with the same letters is another name.
        assert!(!under.matches("files.example.com"));
        assert!(!under.matches("evilfiles.example.com"));
        assert!(!under.matches(".files.example.com"));
        assert_eq!(under.to_string(), "*.files.example.com");

        for bad in [
            "*",
            "*.com",
            "*.*.example.com",
            "a.*.example.com",
            "*.10.0.0.1",
        ] {
            assert!(HostPattern::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_token_is_carried_as_a_bearer_or_in_a_header_of_its_own() {
        let bearer = Carried::parse("bearer").unwrap();
        assert_eq!(
            (bearer.header(), bearer.prefix()),
            ("authorization", "Bearer ")
        );
        let token = Carried::parse("token").unwrap();
        assert_eq!(
            (token.header(), token.prefix()),
            ("authorization", "Token ")
        );
        assert_eq!(token.to_string(), "token");
        let own = Carried::parse("header:x-api-key").unwrap();
        assert_eq!((own.header(), own.prefix()), ("x-api-key", ""));
        assert_eq!(own.to_string(), "header:x-api-key");
        // A header that decides where a request goes or how it is framed
        // is not one a token rides in, and a name has one spelling.
        for bad in [
            "Bearer",
            "Token",
            "basic",
            "header:",
            "header:X-Api-Key",
            "header:host",
            "header:authorization",
            "header:cookie",
            "header:content-length",
            "header:transfer-encoding",
            "header:proxy-authorization",
            "header:sec-fetch-site",
            "header:x api key",
            "header:x-api-key: v",
        ] {
            assert!(Carried::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_path_pattern_matches_segment_by_segment() {
        let p = PathPattern::parse("/v2/invoices/*/pdf").unwrap();
        assert!(p.matches("/v2/invoices/abc-123/pdf"));
        for other in [
            "/v2/invoices/abc/pdf/",
            "/v2/invoices//pdf",
            "/v2/invoices/a/b/pdf",
            "/v2/invoices/abc",
            "/v2/invoices/abc/csv",
            "/v2/invoices/../pdf",
            "/v2/invoices/./pdf",
            "/v2/invoices/a%2Fb/pdf",
            "/v2/invoices/a;x=1/pdf",
            "/v2/invoices/a b/pdf",
            "v2/invoices/abc/pdf",
            "//v2/invoices/abc/pdf",
            "",
        ] {
            assert!(!p.matches(other), "{other}");
        }
        // A request cannot bring its own wildcard to a literal segment.
        let literal = PathPattern::parse("/v2/invoices/latest").unwrap();
        assert!(!literal.matches("/v2/invoices/*"));
        assert!(PathPattern::parse("/").unwrap().matches("/"));
        // A slash at the end is part of the path, in both, and `*` is
        // never nothing.
        let ends = PathPattern::parse("/v2/*/cost/").unwrap();
        assert_eq!(ends.to_string(), "/v2/*/cost/");
        assert!(ends.matches("/v2/a/cost/"));
        for other in ["/v2/a/cost", "/v2/a/cost//", "/v2//cost/", "/v2/a/cost/x"] {
            assert!(!ends.matches(other), "{other}");
        }
        assert!(!PathPattern::parse("/v2/*").unwrap().matches("/v2/"));
        assert!(!PathPattern::parse("/").unwrap().matches("//"));

        for bad in [
            "",
            "v2",
            "//",
            "/v2//",
            "/v2//x",
            "/v2/..",
            "/v2/a*",
            "/v2/**",
            "/v2/a%20b",
            "/v2/a?b",
        ] {
            assert!(PathPattern::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_use_admits_its_method_path_and_listed_query_keys_only() {
        let u = Use::new(Method::Get, "/v2/invoices", &["page", "per_page"]).unwrap();
        assert!(u.admits(Method::Get, "/v2/invoices"));
        assert!(u.admits(Method::Get, "/v2/invoices?page=2&per_page=50"));
        assert!(u.admits(Method::Get, "/v2/invoices?page=2"));
        for (method, target) in [
            (Method::Post, "/v2/invoices"),
            (Method::Get, "/v2/invoices?cursor=x"),
            (Method::Get, "/v2/invoices?page=1&page=2"),
            (Method::Get, "/v2/invoices?page=1&"),
            (Method::Get, "/v2/invoices?page"),
            (Method::Get, "/v2/invoices?page&per_page=2"),
            (Method::Get, "/v2/invoices?page=a%26b"),
            (Method::Get, "/v2/invoices?page=1#frag"),
            (Method::Get, "/v2/invoices?page=1?per_page=2"),
            (Method::Get, "/v2/invoices/x"),
        ] {
            assert!(!u.admits(method, target), "{method} {target}");
        }
        // The keys of one request are bounded like every other list.
        let keys: Vec<String> = (0..=MAX_LISTED).map(|i| format!("k{i:02}")).collect();
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        assert!(Use::new(Method::Get, "/v2/x", &keys[..MAX_LISTED]).is_ok());
        assert!(Use::new(Method::Get, "/v2/x", &keys).is_err());

        // What the owner types and what a listing prints are one form.
        assert_eq!(u.to_string(), "GET /v2/invoices?page&per_page");
        assert_eq!(Use::parse("GET /v2/invoices?per_page&page").unwrap(), u);
        assert_eq!(Use::parse(&u.to_string()).unwrap(), u);
        for bad in [
            "GET",
            "/v2/invoices",
            "get /v2/invoices",
            "GET  /v2/invoices",
            "GET /v2/invoices?",
            "GET /v2/invoices?a=1",
            "TRACE /x",
        ] {
            assert!(Use::parse(bad).is_err(), "{bad}");
        }

        // A use that lists no key admits no query, an empty one included.
        let bare = Use::new(Method::Get, "/v2/balance", &[]).unwrap();
        assert!(bare.admits(Method::Get, "/v2/balance"));
        assert!(!bare.admits(Method::Get, "/v2/balance?"));
        assert!(!bare.admits(Method::Get, "/v2/balance?x=1"));
    }

    fn token() -> NewEntry {
        NewEntry {
            handle: Handle::parse("acme-cloud/api_token").unwrap(),
            username: Some("lab@example.org".into()),
            origins: vec![Origin::parse("https://api.example.com").unwrap()],
            uses: vec![
                Use::new(Method::Get, "/v2/invoices/*/pdf", &[]).unwrap(),
                Use::new(Method::Get, "/v2/invoices", &["page"]).unwrap(),
            ],
            hops: vec![HostPattern::parse("*.files.example.com").unwrap()],
            carried: Some(Carried::Bearer),
        }
    }

    const ID: EntryId = EntryId([7; 16]);

    #[test]
    fn each_kind_lists_what_its_use_needs_and_no_more() {
        assert!(Entry::make(token(), ID, 1).is_ok());

        // A token to two hosts, or with no request listed.
        let mut two = token();
        two.origins
            .push(Origin::parse("https://other.example.com").unwrap());
        assert!(Entry::make(two, ID, 1).is_err());
        let mut none = token();
        none.uses.clear();
        assert!(Entry::make(none, ID, 1).is_err());
        let mut nowhere = token();
        nowhere.origins.clear();
        assert!(Entry::make(nowhere, ID, 1).is_err());

        // A password is filled, never attached: an account, and no requests.
        let password = NewEntry {
            handle: Handle::parse("acme-cloud/password").unwrap(),
            username: Some("lab@example.org".into()),
            origins: vec![
                Origin::parse("https://login.example.com").unwrap(),
                Origin::parse("https://www.example.com").unwrap(),
            ],
            uses: vec![],
            hops: vec![],
            carried: None,
        };
        assert!(Entry::make(password.clone(), ID, 1).is_ok());
        let mut carried = password.clone();
        carried.carried = Some(Carried::Bearer);
        assert!(Entry::make(carried, ID, 1).is_err());
        // A token says how it is carried; a signing key is carried in nothing.
        let mut unsaid = token();
        unsaid.carried = None;
        assert!(Entry::make(unsaid, ID, 1).is_err());
        let mut signing = token();
        signing.handle = Handle::parse("acme-cloud/signing_key").unwrap();
        assert!(Entry::make(signing.clone(), ID, 1).is_err());
        signing.carried = None;
        assert!(Entry::make(signing, ID, 1).is_ok());
        let mut anonymous = password.clone();
        anonymous.username = None;
        assert!(Entry::make(anonymous, ID, 1).is_err());
        let mut attached = password.clone();
        attached.uses = token().uses;
        assert!(Entry::make(attached, ID, 1).is_err());
        let mut hopping = password;
        hopping.hops = token().hops;
        assert!(Entry::make(hopping, ID, 1).is_err());
    }

    #[test]
    fn the_binding_is_the_same_however_the_lists_were_typed() {
        let a = Entry::make(token(), ID, 1).unwrap();
        let mut typed = token();
        typed.uses.reverse();
        typed.uses.push(typed.uses[0].clone());
        let b = Entry::make(typed, ID, 1).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.binding(), b.binding());
    }

    #[test]
    fn the_binding_changes_with_every_fixed_field() {
        let base = Entry::make(token(), ID, 1).unwrap();
        let mut seen = vec![base.binding()];
        let mut differs = |label: &str, e: Entry| {
            let d = e.binding();
            assert!(!seen.contains(&d), "{label} left the binding as another's");
            seen.push(d);
        };

        differs("id", Entry::make(token(), EntryId([8; 16]), 1).unwrap());
        differs("added", Entry::make(token(), ID, 2).unwrap());

        let mut e = token();
        e.username = None;
        differs("no account", Entry::make(e, ID, 1).unwrap());
        let mut e = token();
        e.username = Some("other@example.org".into());
        differs("account", Entry::make(e, ID, 1).unwrap());
        let mut e = token();
        e.origins = vec![Origin::parse("https://api.example.net").unwrap()];
        differs("origin", Entry::make(e, ID, 1).unwrap());
        let mut e = token();
        e.uses
            .push(Use::new(Method::Post, "/v2/invoices", &[]).unwrap());
        differs("a use more", Entry::make(e, ID, 1).unwrap());
        let mut e = token();
        e.uses = vec![Use::new(Method::Get, "/v2/invoices", &["page", "per_page"]).unwrap()];
        differs("a query key more", Entry::make(e, ID, 1).unwrap());
        let mut e = token();
        e.hops.clear();
        differs("no hop", Entry::make(e, ID, 1).unwrap());
        let mut e = token();
        e.hops = vec![HostPattern::parse("files.example.com").unwrap()];
        differs("hop", Entry::make(e, ID, 1).unwrap());
        let mut e = token();
        e.handle = Handle::parse("acme-cloud/signing_key").unwrap();
        e.carried = None;
        differs("kind", Entry::make(e, ID, 1).unwrap());
        let mut e = token();
        e.carried = Some(Carried::parse("header:x-api-key").unwrap());
        differs("carried", Entry::make(e, ID, 1).unwrap());
    }

    /// The length in front of each field is what this rests on: without
    /// it, an account `ab` before an origin list would read the same as an
    /// account `a` before a list that began with `b`.
    #[test]
    fn a_field_cannot_borrow_from_its_neighbour() {
        let mut a = token();
        a.uses = vec![Use::new(Method::Get, "/a", &["b", "c"]).unwrap()];
        let mut b = token();
        b.uses = vec![
            Use::new(Method::Get, "/a", &["b"]).unwrap(),
            Use::new(Method::Get, "/a", &["c"]).unwrap(),
        ];
        assert_ne!(
            Entry::make(a, ID, 1).unwrap().binding(),
            Entry::make(b, ID, 1).unwrap().binding()
        );
    }

    #[test]
    fn what_is_stored_passes_the_same_parsers_on_the_way_back() {
        let entry = Entry::make(token(), ID, 1).unwrap();
        let text = serde_json::to_string(&entry).unwrap();
        assert_eq!(serde_json::from_str::<Entry>(&text).unwrap(), entry);

        // A stored origin that the parser would refuse does not load.
        let edited = text.replace("https://api.example.com", "https://127.0.0.1");
        assert_ne!(edited, text);
        assert!(serde_json::from_str::<Entry>(&edited).is_err());
        // Nor does a field this build does not know.
        let extra = text.replacen('{', "{\"note\":\"x\",", 1);
        assert!(serde_json::from_str::<Entry>(&extra).is_err());
    }
}
