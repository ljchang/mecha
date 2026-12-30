//! A vendor's definition: everything about reading from it except the
//! secret, as data the vault reads. It says how the vendor's invoices are
//! fetched, or which reads a caller may ask for (its lookups), or both.
//!
//! **A definition is a file root wrote, never code in this repository**
//! (docs/VAULT-DESIGN.md V18). Which vendors an owner has accounts with
//! is the owner's business, and a definition names one: its host, the
//! reads it may be asked for, how to find an invoice's id, month and
//! amount in the answer, and the names its charges appear under on a card
//! statement. The files sit in a directory only root can write. A process
//! of the owner's that could write one could point an approved token at
//! requests the owner never saw.
//!
//! **An entry is approved for one definition, by its digest.** The owner
//! is shown the entry and the definition together, and the approval
//! records both. A definition edited afterwards has another digest, so
//! the entry is no longer the approved one until the owner looks again.

use crate::entry::{
    own_header, Carried, Digest, Entry, EntryId, Handle, HostPattern, Invalid, Kind, Method,
    NewEntry, Origin, Use,
};
use crate::store::Unreadable;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const VERSION: u32 = 1;
/// The most definitions a directory is read for.
pub const MAX_DEFINITIONS: usize = 64;
/// No definition is near this size.
const MAX_FILE: u64 = 64 * 1024;
const SUFFIX: &str = ".json";

fn invalid<T>(why: impl Into<String>) -> Result<T, Invalid> {
    Err(Invalid(why.into()))
}

/// The month a card is charged, against the month an invoice is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Charged {
    /// The invoice for a month is charged in that month.
    SameMonth,
    /// The invoice for a month is charged early in the next one.
    NextMonth,
}

/// Further pages of a list: a query key that counts from 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pages {
    pub param: String,
    /// The most pages one fetch reads.
    pub max: u32,
}

/// The read that lists invoices, and where each one's fields are in the
/// JSON that comes back. Each place is a JSON pointer (RFC 6901).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    /// A path with no `*`: the list is one request.
    pub path: String,
    /// Query keys and values sent as they are.
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    #[serde(default)]
    pub pages: Option<Pages>,
    /// The array of invoices in the answer. Empty when the answer is the
    /// array.
    pub items: String,
    /// In one invoice: its id, which goes into the file's path.
    pub id: String,
    /// In one invoice: text that starts with its month, `YYYY-MM`.
    pub period: String,
    /// In one invoice: its total, as a number or as text.
    #[serde(default)]
    pub amount: Option<String>,
}

/// The read that fetches one invoice's file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    /// A path with one segment `{id}`.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub version: u32,
    /// The vendor half of the entry's handle, and the file's name.
    pub vendor: String,
    /// The vendor as the owner reads it.
    pub name: String,
    /// What its charges are called on a card statement. With `charged`,
    /// `list` and `file`, what fetching its invoices takes: a definition
    /// states all four or none ([`Definition::invoices`]).
    #[serde(default)]
    pub descriptors: Vec<String>,
    pub origin: Origin,
    /// How a token goes on a request. Absent where the secret signs and
    /// is sent nowhere (`aws`).
    #[serde(default)]
    pub carried: Option<Carried>,
    #[serde(default)]
    pub hops: Vec<HostPattern>,
    #[serde(default)]
    pub charged: Option<Charged>,
    #[serde(default)]
    pub list: Option<List>,
    #[serde(default)]
    pub file: Option<File>,
    // Every field from here on is left out of the text when it is not
    // stated. An approval names a digest of that text, and one given
    // before the field existed still stands.
    /// Reads a caller may ask for by name, as `GET /v2/orders?page` or
    /// `GET /v2/orders/*`: never anything but a `GET`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lookups: Vec<String>,
    /// Who the secret signs in as, where it is traded for a pass. An
    /// identifier and not a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Headers every lookup carries as they are: an account's number, a
    /// language. Never a key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// For the one API whose requests are signed. How its invoices are
    /// asked for is the vault's code (`aws.rs`), so `list` and `file` are
    /// not stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws: Option<Aws>,
}

/// Whose AWS invoices, and which key signs for them. Neither is a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aws {
    pub account: String,
    pub access_key_id: String,
}

impl Aws {
    fn check(&self) -> Result<(), Invalid> {
        if self.account.len() != 12 || !self.account.bytes().all(|b| b.is_ascii_digit()) {
            return invalid("an AWS account is its 12 digits");
        }
        // `AKIA` is a user's own key. The other kinds need a session token
        // beside them, which nothing here sends.
        let key = &self.access_key_id;
        if !key.starts_with("AKIA")
            || !(16..=128).contains(&key.len())
            || !key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return invalid("an AWS access key id is a user's own: AKIA and capitals and digits");
        }
        Ok(())
    }
}

/// What a definition says of a vendor's invoices.
#[derive(Debug, Clone, Copy)]
pub struct Invoices<'a> {
    pub list: &'a List,
    pub file: &'a File,
}

/// Whether text from outside may stand as one segment of a path or one
/// part of a file's name: letters, digits and `. _ ~ -`, at most 128 of
/// them, and not `.` or `..`. The one rule for an invoice's id wherever
/// it names something.
pub fn plain_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
}

fn shown_text(what: &str, s: &str, min: usize, max: usize) -> Result<(), Invalid> {
    let n = s.chars().count();
    let ok = (min..=max).contains(&n)
        && s.trim() == s
        && s.chars().all(|c| c == ' ' || c.is_ascii_graphic());
    if !ok {
        return invalid(format!(
            "{what} {s:?} is not {min} to {max} plain characters with no space at either end"
        ));
    }
    Ok(())
}

fn key(what: &str, s: &str) -> Result<(), Invalid> {
    let ok = !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'));
    if !ok {
        return invalid(format!(
            "{what} {s:?} is not plain letters, digits and . _ ~ -"
        ));
    }
    Ok(())
}

fn pointer(what: &str, s: &str, may_be_root: bool) -> Result<(), Invalid> {
    // RFC 6901: `~` is only ever `~0` or `~1`. Caught here, when the
    // file is read, and not as a place nothing is found at on a fetch.
    let escaped = s
        .split('~')
        .skip(1)
        .all(|after| after.starts_with(['0', '1']));
    let ok = s.len() <= 128
        && !s.chars().any(char::is_control)
        && escaped
        && (s.starts_with('/') || (may_be_root && s.is_empty()));
    if !ok {
        return invalid(format!(
            "{what} {s:?} is not a place in the answer: a JSON pointer, starting with a slash"
        ));
    }
    Ok(())
}

impl Definition {
    /// Reads a definition's text and checks it.
    pub fn parse(text: &str) -> Result<Definition, Invalid> {
        let definition: Definition =
            serde_json::from_str(text).map_err(|e| Invalid(e.to_string()))?;
        definition.check()?;
        Ok(definition)
    }

    pub fn check(&self) -> Result<(), Invalid> {
        if self.version != VERSION {
            return invalid(format!(
                "version {} is not one this build reads",
                self.version
            ));
        }
        self.handle()?;
        shown_text("the name", &self.name, 1, 64)?;
        if self.hops.len() > 8 {
            return invalid("a definition lists at most 8 hosts to follow to");
        }
        if self.aws.is_some() != self.carried.is_none() {
            return invalid("a definition states how its token is `carried`, or `aws`, not both");
        }
        match self.invoices() {
            _ if self.aws.is_some() => self.check_aws()?,
            Some(invoices) if self.charged.is_some() => {
                self.check_descriptors()?;
                invoices.check()?;
            }
            _ if self.charged.is_some()
                || self.list.is_some()
                || self.file.is_some()
                || !self.descriptors.is_empty() =>
            {
                return invalid(
                    "a definition states all of `descriptors`, `charged`, `list` and `file`, \
                     or none of them",
                );
            }
            None if self.lookups.is_empty() => {
                return invalid("a definition states how invoices are fetched, or lookups");
            }
            _ => {}
        }
        self.check_lookups()?;
        // And the whole entry, under the entry's own rules.
        self.entry(None)?.check()
    }

    /// The handle of the entry this definition is for.
    pub fn handle(&self) -> Result<Handle, Invalid> {
        let kind = match self.aws {
            Some(_) => Kind::SigningKey,
            None => Kind::ApiToken,
        };
        Handle::new(&self.vendor, kind)
    }

    /// Whether it says how the vendor's invoices are fetched, either way.
    pub fn has_invoices(&self) -> bool {
        self.aws.is_some() || self.invoices().is_some()
    }

    fn check_aws(&self) -> Result<(), Invalid> {
        if let Some(aws) = &self.aws {
            aws.check()?;
        }
        self.check_descriptors()?;
        if self.charged.is_none() {
            return invalid("a definition for `aws` states `charged`");
        }
        if self.list.is_some() || self.file.is_some() || !self.lookups.is_empty() {
            return invalid("how AWS is asked is the vault's: leave out list, file and lookups");
        }
        // Each invoice is a link to another host.
        if self.hops.is_empty() {
            return invalid("a definition for `aws` lists the host its files are on in `hops`");
        }
        Ok(())
    }

    /// How its invoices are fetched, where it says.
    pub fn invoices(&self) -> Option<Invoices<'_>> {
        Some(Invoices {
            list: self.list.as_ref()?,
            file: self.file.as_ref()?,
        })
    }

    /// The month of the invoice a charge in `charged` pays for. `None`
    /// for the first month there is, charged a month on.
    pub fn invoiced(&self, charged: crate::fetch::Period) -> Option<crate::fetch::Period> {
        match self.charged? {
            Charged::SameMonth => Some(charged),
            Charged::NextMonth => charged.before(),
        }
    }

    fn check_descriptors(&self) -> Result<(), Invalid> {
        if self.descriptors.is_empty() || self.descriptors.len() > 16 {
            return invalid("a definition states 1 to 16 names its charges appear under");
        }
        for descriptor in &self.descriptors {
            // Short enough to match by accident is too short: a statement
            // line is matched by containing one of these.
            shown_text("the statement name", descriptor, 4, 40)?;
        }
        Ok(())
    }

    fn check_lookups(&self) -> Result<(), Invalid> {
        for lookup in self.looks_up()? {
            if lookup.method != Method::Get {
                return invalid(format!("a lookup only reads, and {lookup} is not a GET"));
            }
        }
        let traded = matches!(self.carried, Some(Carried::Traded(_)));
        if traded != self.client_id.is_some() {
            return invalid("a traded secret has a `client_id`, and no other does");
        }
        if let Some(client_id) = &self.client_id {
            shown_text("the client id", client_id, 1, 128)?;
        }
        // An invoice is fetched with the stored token and nothing else.
        if self.has_invoices() && (traded || !self.headers.is_empty()) {
            return invalid("a traded secret and fixed headers are for lookups, not for invoices");
        }
        if self.headers.len() > 16 {
            return invalid("a definition states at most 16 headers");
        }
        for (name, value) in &self.headers {
            if !own_header(name) || self.carried.as_ref().is_some_and(|c| c.header() == name) {
                return invalid(format!("{name:?} is not a header a definition can state"));
            }
            shown_text("the header's value", value, 1, 128)?;
        }
        Ok(())
    }

    /// The reads a caller may ask for.
    pub fn looks_up(&self) -> Result<Vec<Use>, Invalid> {
        self.lookups.iter().map(|text| Use::parse(text)).collect()
    }

    /// Every request the entry lists.
    fn uses(&self) -> Result<Vec<Use>, Invalid> {
        let mut uses = match self.invoices() {
            // Every operation is this one request. Which two are signed is
            // in `aws.rs`, and shown to the owner in words.
            _ if self.aws.is_some() => vec![Use::new(Method::Post, "/", &[])?],
            Some(invoices) => Vec::from(invoices.uses()?),
            None => Vec::new(),
        };
        uses.extend(self.looks_up()?);
        Ok(uses)
    }

    /// The entry this definition is for, with the owner's account name.
    /// `Err` only for a definition that did not come through [`check`]:
    /// one built by hand, or read off a wire from a build that lets
    /// something else through.
    ///
    /// [`check`]: Definition::check
    pub fn entry(&self, account: Option<String>) -> Result<NewEntry, Invalid> {
        Ok(NewEntry {
            handle: self.handle()?,
            username: account,
            origins: vec![self.origin.clone()],
            uses: self.uses()?,
            hops: self.hops.clone(),
            carried: self.carried.clone(),
        })
    }

    /// Whether an entry is the one this definition describes: its handle,
    /// its one host, exactly these requests and hosts to follow to, and
    /// how the token is carried. The account name is the owner's.
    pub fn describes(&self, entry: &Entry) -> bool {
        let Ok(want) = self
            .entry(entry.username.clone())
            .and_then(|new| Entry::make(new, EntryId([0; 16]), 0))
        else {
            return false;
        };
        want.handle == entry.handle
            && want.origins == entry.origins
            && want.uses == entry.uses
            && want.hops == entry.hops
            && want.carried == entry.carried
    }

    /// What an approval names. Over the definition as read, so that
    /// spacing in the file is not part of it and every field is.
    pub fn digest(&self) -> Digest {
        let mut bytes = b"mecha-vault definition v1\0".to_vec();
        bytes.extend(serde_json::to_vec(self).expect("a definition is plain data"));
        Digest::of(&bytes)
    }
}

impl Invoices<'_> {
    fn check(&self) -> Result<(), Invalid> {
        if self.list.path.contains('*') {
            return invalid("the list is one request: its path has no `*`");
        }
        if self.list.query.len() > 8 {
            return invalid("the list sends at most 8 query keys");
        }
        for (k, v) in &self.list.query {
            key("the query key", k)?;
            key("the query value", v)?;
        }
        if let Some(pages) = &self.list.pages {
            key("the page key", &pages.param)?;
            if self.list.query.contains_key(&pages.param) {
                return invalid("the page key is not also a fixed query key");
            }
            if !(1..=20).contains(&pages.max) {
                return invalid("a fetch reads 1 to 20 pages of a list");
            }
        }
        pointer("items", &self.list.items, true)?;
        pointer("id", &self.list.id, false)?;
        pointer("period", &self.list.period, false)?;
        if let Some(amount) = &self.list.amount {
            pointer("amount", amount, false)?;
        }
        let ids = self.file.path.split('/').filter(|s| *s == "{id}").count();
        if ids != 1 || self.file.path.replace("{id}", "").contains(['{', '}', '*']) {
            return invalid("the file's path has one segment `{id}`, and no other `{`, `}` or `*`");
        }
        // The two requests, as the entry will list them, and each as it
        // will be sent: built here so a definition that could not be
        // used is refused when it is read and not on the first fetch.
        let uses = self.uses()?;
        let listed = self.list_target(1);
        if !uses[0].admits(Method::Get, &listed) {
            return invalid(format!(
                "the list request {listed:?} is not one an entry can list"
            ));
        }
        let fetched = self
            .file_target("an-id")
            .ok_or_else(|| Invalid("the file's path does not take an id".into()))?;
        if !uses[1].admits(Method::Get, &fetched) {
            return invalid(format!(
                "the file request {fetched:?} is not one an entry can list"
            ));
        }
        Ok(())
    }

    /// The two requests: the list, then the file.
    pub fn uses(&self) -> Result<[Use; 2], Invalid> {
        let mut keys: Vec<&str> = self.list.query.keys().map(String::as_str).collect();
        if let Some(pages) = &self.list.pages {
            keys.push(&pages.param);
        }
        Ok([
            Use::new(Method::Get, &self.list.path, &keys)?,
            Use::new(Method::Get, &self.file.path.replace("{id}", "*"), &[])?,
        ])
    }

    /// The list request for one page, as a path and query.
    pub fn list_target(&self, page: u32) -> String {
        let mut pairs: Vec<String> = self
            .list
            .query
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        if let Some(pages) = &self.list.pages {
            pairs.push(format!("{}={page}", pages.param));
        }
        match pairs.is_empty() {
            true => self.list.path.clone(),
            false => format!("{}?{}", self.list.path, pairs.join("&")),
        }
    }

    /// The file request for one invoice, or `None` for an id that is not
    /// a plain path segment. An id is a vendor's text and goes into a
    /// path, so one with a slash, a dot-dot or a `%` is not used.
    pub fn file_target(&self, id: &str) -> Option<String> {
        plain_segment(id).then(|| self.file.path.replace("{id}", id))
    }
}

/// The definitions in a directory, and what there is not one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Definitions {
    pub found: Vec<Definition>,
    /// Files that are not a definition, each by its name.
    pub unreadable: Vec<Unreadable>,
    /// What is wrong with the directory as a whole: it is not root's
    /// alone, it could not be listed, or it holds more files than are
    /// read. With this set, a vendor that was not found may still have
    /// a file nobody read.
    #[serde(default)]
    pub directory: Option<Unreadable>,
}

impl Definitions {
    /// Reads a directory of definitions that must be `whose` alone to
    /// write: root's, unless a test says otherwise.
    ///
    /// A directory that is not there holds none, which is a vault with no
    /// vendors. Anything else that is wrong is reported and not used: a
    /// directory or a file somebody else can write, a link, a file that
    /// does not parse, one named for another vendor.
    pub fn load(dir: &Path, whose: u32) -> Definitions {
        let mut all = Definitions::default();
        let whole = |why: String| Unreadable {
            file: dir.display().to_string(),
            why,
        };
        let meta = match std::fs::symlink_metadata(dir) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return all,
            Err(e) => {
                all.directory = Some(whole(e.to_string()));
                return all;
            }
        };
        if let Err(why) = only_theirs(&meta, whose, true) {
            all.directory = Some(whole(why));
            return all;
        }
        let listing = match std::fs::read_dir(dir) {
            Ok(listing) => listing,
            Err(e) => {
                all.directory = Some(whole(e.to_string()));
                return all;
            }
        };
        let mut files = Vec::new();
        for item in listing {
            match item {
                Ok(item) => files.push(item.file_name().to_string_lossy().into_owned()),
                // A listing that stopped part way is not a whole one.
                Err(e) => all.directory = Some(whole(e.to_string())),
            }
        }
        files.retain(|name| name.ends_with(SUFFIX) && !name.starts_with('.'));
        files.sort();
        if files.len() > MAX_DEFINITIONS {
            all.directory = Some(whole(format!(
                "it holds {} definitions, and the first {MAX_DEFINITIONS} are read",
                files.len()
            )));
            files.truncate(MAX_DEFINITIONS);
        }
        for file in files {
            match read_one(&dir.join(&file), &file, whose) {
                Ok(definition) => all.found.push(definition),
                Err(why) => all.unreadable.push(Unreadable { file, why }),
            }
        }
        all
    }

    /// The definition for an entry, if its vendor has one.
    ///
    /// `Err` when that cannot be known: the directory could not be read,
    /// or there is a file for this vendor that is not a definition. An
    /// entry whose definition is unreadable must not be treated as an
    /// entry with none.
    pub fn of(&self, handle: &Handle) -> Result<Option<&Definition>, Unreadable> {
        if !matches!(handle.kind(), Kind::ApiToken | Kind::SigningKey) {
            return Ok(None);
        }
        let file = format!("{}{SUFFIX}", handle.vendor());
        if let Some(found) = self.found.iter().find(|d| d.vendor == handle.vendor()) {
            return Ok(Some(found));
        }
        // A file by this vendor's name that is not a definition, or a
        // directory that was not read whole.
        match self
            .unreadable
            .iter()
            .find(|u| u.file == file)
            .or(self.directory.as_ref())
        {
            Some(unreadable) => Err(unreadable.clone()),
            None => Ok(None),
        }
    }
}

fn only_theirs(meta: &std::fs::Metadata, whose: u32, dir: bool) -> Result<(), String> {
    if dir != meta.is_dir() || (!dir && !meta.is_file()) {
        return Err(match dir {
            true => "it is not a directory".into(),
            false => "it is not a plain file".into(),
        });
    }
    if meta.uid() != whose {
        return Err(format!("it belongs to user {}, not {whose}", meta.uid()));
    }
    if meta.mode() & 0o022 != 0 {
        return Err("others can write it".into());
    }
    Ok(())
}

fn read_one(path: &Path, file: &str, whose: u32) -> Result<Definition, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    only_theirs(&meta, whose, false)?;
    read_named(path, file, &meta)
}

/// Whether a file is a definition the vault would read, wherever it is
/// and whoever it belongs to: what an installer asks before it puts one
/// in place. The vault itself reads only its own directory.
pub fn check_file(path: &Path) -> Result<Definition, String> {
    let file = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("it has no name")?;
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("it is not a plain file".into());
    }
    read_named(path, file, &meta)
}

fn read_named(path: &Path, file: &str, meta: &std::fs::Metadata) -> Result<Definition, String> {
    if meta.len() > MAX_FILE {
        return Err(format!(
            "it is {} bytes, more than a definition is",
            meta.len()
        ));
    }
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let definition = Definition::parse(&text).map_err(|e| e.to_string())?;
    if format!("{}{SUFFIX}", definition.vendor) != file {
        return Err(format!(
            "it defines {}, and a definition is in the file named for its vendor",
            definition.vendor
        ));
    }
    Ok(definition)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    pub(crate) const ACME: &str = r#"{
        "version": 1,
        "vendor": "acme-cloud",
        "name": "Acme Cloud",
        "descriptors": ["ACME*CLOUD", "ACMECLOUD.EXAMPLE"],
        "origin": "https://api.example.com",
        "carried": "bearer",
        "hops": ["*.files.example.com"],
        "charged": "next_month",
        "list": {
            "path": "/v2/invoices",
            "query": {"per_page": "100"},
            "pages": {"param": "page", "max": 3},
            "items": "/invoices",
            "id": "/invoice_uuid",
            "period": "/invoice_period",
            "amount": "/amount"
        },
        "file": {"path": "/v2/invoices/{id}/pdf"}
    }"#;

    pub(crate) fn acme() -> Definition {
        Definition::parse(ACME).unwrap()
    }

    /// One change to the fixture's JSON.
    type Edit = Box<dyn FnOnce(&mut serde_json::Value)>;
    /// One change to the entry a definition describes.
    type Differs = Box<dyn Fn(&mut NewEntry)>;

    fn with(edit: impl FnOnce(&mut serde_json::Value)) -> Result<Definition, Invalid> {
        let mut value: serde_json::Value = serde_json::from_str(ACME).unwrap();
        edit(&mut value);
        Definition::parse(&value.to_string())
    }

    #[test]
    fn a_definition_states_the_entry_and_the_two_requests() {
        let d = acme();
        assert_eq!(d.handle().unwrap().to_string(), "acme-cloud/api_token");
        let uses = d.uses().unwrap();
        assert_eq!(uses[0].to_string(), "GET /v2/invoices?page&per_page");
        assert_eq!(uses[1].to_string(), "GET /v2/invoices/*/pdf");
        assert_eq!(
            d.invoices().unwrap().list_target(2),
            "/v2/invoices?per_page=100&page=2"
        );
        assert_eq!(
            d.invoices().unwrap().file_target("inv-1.a_b~c").as_deref(),
            Some("/v2/invoices/inv-1.a_b~c/pdf")
        );
        // Each request as sent is one the entry lists.
        assert!(uses[0].admits(Method::Get, &d.invoices().unwrap().list_target(3)));
        assert!(uses[1].admits(
            Method::Get,
            &d.invoices().unwrap().file_target("inv-1").unwrap()
        ));

        let entry = Entry::make(
            d.entry(Some("lab@example.org".into())).unwrap(),
            EntryId([1; 16]),
            5,
        )
        .unwrap();
        assert_eq!(entry.origins, std::slice::from_ref(&d.origin));
        assert_eq!(entry.carried, Some(Carried::Bearer));
        assert!(d.describes(&entry));
    }

    /// An id is a vendor's text and goes into a path.
    #[test]
    fn an_id_that_is_not_a_plain_segment_is_not_put_in_a_path() {
        let d = acme();
        for id in [
            "", ".", "..", "a/b", "a%2Fb", "a b", "a?b=c", "a#b", "{id}", "*",
        ] {
            assert_eq!(d.invoices().unwrap().file_target(id), None, "{id:?}");
        }
        assert_eq!(d.invoices().unwrap().file_target(&"a".repeat(129)), None);
    }

    #[test]
    fn a_definition_that_could_not_be_used_is_refused_when_it_is_read() {
        let bad: Vec<(&str, Edit)> = vec![
            ("a later version", Box::new(|v| v["version"] = 2.into())),
            ("an unknown field", Box::new(|v| v["extra"] = 1.into())),
            (
                "a vendor that is no handle",
                Box::new(|v| v["vendor"] = "Acme Cloud".into()),
            ),
            (
                "no descriptors",
                Box::new(|v| v["descriptors"] = serde_json::json!([])),
            ),
            (
                "a descriptor short enough to match anything",
                Box::new(|v| v["descriptors"] = serde_json::json!(["AC"])),
            ),
            (
                "a descriptor with a line break",
                Box::new(|v| v["descriptors"] = serde_json::json!(["ACME\nCLOUD"])),
            ),
            (
                "a name with a line break",
                Box::new(|v| v["name"] = "Acme\nCloud".into()),
            ),
            (
                "an origin that is not https",
                Box::new(|v| v["origin"] = "http://api.example.com".into()),
            ),
            (
                "an origin by address",
                Box::new(|v| v["origin"] = "https://127.0.0.1".into()),
            ),
            (
                "a header that frames the request",
                Box::new(|v| v["carried"] = "header:host".into()),
            ),
            (
                "a list path with a wildcard",
                Box::new(|v| v["list"]["path"] = "/v2/*/invoices".into()),
            ),
            (
                "a list path with an encoded slash",
                Box::new(|v| v["list"]["path"] = "/v2/a%2Fb".into()),
            ),
            (
                "a query value that needs encoding",
                Box::new(|v| v["list"]["query"]["per_page"] = "1 0".into()),
            ),
            (
                "a page key that is also fixed",
                Box::new(|v| v["list"]["pages"]["param"] = "per_page".into()),
            ),
            (
                "no pages at all",
                Box::new(|v| v["list"]["pages"]["max"] = 0.into()),
            ),
            (
                "more pages than a fetch reads",
                Box::new(|v| v["list"]["pages"]["max"] = 21.into()),
            ),
            (
                "an id place that is no pointer",
                Box::new(|v| v["list"]["id"] = "invoice_uuid".into()),
            ),
            ("no id place", Box::new(|v| v["list"]["id"] = "".into())),
            (
                "a place with a bare tilde",
                Box::new(|v| v["list"]["id"] = "/a~b".into()),
            ),
            (
                "a place that ends in a tilde",
                Box::new(|v| v["list"]["period"] = "/a~".into()),
            ),
            (
                "a place with an escape there is none of",
                Box::new(|v| v["list"]["amount"] = "/a~2b".into()),
            ),
            (
                "a file path with no id",
                Box::new(|v| v["file"]["path"] = "/v2/invoices/pdf".into()),
            ),
            (
                "a file path with two ids",
                Box::new(|v| v["file"]["path"] = "/v2/{id}/{id}".into()),
            ),
            (
                "a file path with a wildcard",
                Box::new(|v| v["file"]["path"] = "/v2/*/{id}".into()),
            ),
            (
                "an id inside a segment",
                Box::new(|v| v["file"]["path"] = "/v2/invoice-{id}".into()),
            ),
            (
                "a month the build does not know",
                Box::new(|v| v["charged"] = "two_months_on".into()),
            ),
        ];
        for (what, edit) in bad {
            assert!(with(edit).is_err(), "{what} was taken");
        }
        // And what is allowed to be absent is.
        let lean = with(|v| {
            v["list"].as_object_mut().unwrap().remove("pages");
            v["list"].as_object_mut().unwrap().remove("amount");
            v["list"].as_object_mut().unwrap().remove("query");
            v.as_object_mut().unwrap().remove("hops");
            v["list"]["items"] = "".into();
        })
        .unwrap();
        assert_eq!(lean.invoices().unwrap().list_target(1), "/v2/invoices");
        // The two escapes there are, are taken.
        assert!(with(|v| v["list"]["id"] = "/a~1b/c~0d".into()).is_ok());
        assert_eq!(lean.uses().unwrap()[0].to_string(), "GET /v2/invoices");
    }

    /// The approval names the definition by this, so every field that
    /// decides what is fetched, from where, or which charge it answers
    /// has to move it, and the file's spacing must not.
    #[test]
    fn the_digest_changes_with_every_field_and_not_with_the_files_spacing() {
        let base = acme().digest();
        let respaced: serde_json::Value = serde_json::from_str(ACME).unwrap();
        assert_eq!(
            Definition::parse(&respaced.to_string()).unwrap().digest(),
            base
        );

        let edits: Vec<(&str, Edit)> = vec![
            ("name", Box::new(|v| v["name"] = "Acme".into())),
            (
                "descriptors",
                Box::new(|v| v["descriptors"] = serde_json::json!(["ACME*CLOUD"])),
            ),
            (
                "origin",
                Box::new(|v| v["origin"] = "https://api.example.org".into()),
            ),
            (
                "carried",
                Box::new(|v| v["carried"] = "header:x-api-key".into()),
            ),
            ("hops", Box::new(|v| v["hops"] = serde_json::json!([]))),
            ("charged", Box::new(|v| v["charged"] = "same_month".into())),
            (
                "list path",
                Box::new(|v| v["list"]["path"] = "/v3/invoices".into()),
            ),
            (
                "query",
                Box::new(|v| v["list"]["query"]["per_page"] = "50".into()),
            ),
            ("pages", Box::new(|v| v["list"]["pages"]["max"] = 4.into())),
            ("items", Box::new(|v| v["list"]["items"] = "/data".into())),
            ("id", Box::new(|v| v["list"]["id"] = "/id".into())),
            ("period", Box::new(|v| v["list"]["period"] = "/date".into())),
            (
                "amount",
                Box::new(|v| v["list"]["amount"] = "/total".into()),
            ),
            (
                "file path",
                Box::new(|v| v["file"]["path"] = "/v2/invoices/{id}/csv".into()),
            ),
        ];
        let mut seen = vec![base];
        for (what, edit) in edits {
            let digest = with(edit).unwrap().digest();
            assert!(!seen.contains(&digest), "{what} did not move the digest");
            seen.push(digest);
        }
    }

    #[test]
    fn an_entry_that_differs_from_its_definition_is_not_the_one_it_describes() {
        let d = acme();
        let make = |edit: &dyn Fn(&mut NewEntry)| {
            let mut new = d.entry(None).unwrap();
            edit(&mut new);
            Entry::make(new, EntryId([2; 16]), 9).unwrap()
        };
        assert!(d.describes(&make(&|_| {})));
        assert!(d.describes(&make(&|e| e.username = Some("lab@example.org".into()))));
        let differing: Vec<(&str, Differs)> = vec![
            (
                "another host",
                Box::new(|e| e.origins = vec![Origin::parse("https://api.example.org").unwrap()]),
            ),
            (
                "one more request",
                Box::new(|e| e.uses.push(Use::parse("GET /v2/account/keys").unwrap())),
            ),
            (
                "one request fewer",
                Box::new(|e| {
                    e.uses.pop();
                }),
            ),
            (
                "another host to follow to",
                Box::new(|e| e.hops = vec![HostPattern::parse("files.example.net").unwrap()]),
            ),
            (
                "carried another way",
                Box::new(|e| e.carried = Some(Carried::parse("header:x-api-key").unwrap())),
            ),
        ];
        for (what, edit) in differing {
            assert!(!d.describes(&make(&*edit)), "{what}");
        }
    }

    fn me(dir: &Path) -> u32 {
        std::fs::metadata(dir).unwrap().uid()
    }

    fn put(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).unwrap();
        std::fs::set_permissions(dir.join(file), std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    fn vendors(tmp: &Path) -> std::path::PathBuf {
        let dir = tmp.join("vendors");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    #[test]
    fn a_directory_is_read_and_what_is_wrong_in_it_is_named_and_not_used() {
        let tmp = tempfile::tempdir().unwrap();
        // No directory is no vendors, and nothing is wrong.
        assert_eq!(
            Definitions::load(&tmp.path().join("none"), 0),
            Definitions::default()
        );

        let dir = vendors(tmp.path());
        let me = me(&dir);
        put(&dir, "acme-cloud.json", ACME);
        put(&dir, "other-co.json", ACME);
        put(&dir, "broken.json", "{");
        put(
            &dir,
            "later.json",
            &ACME.replace("\"version\": 1", "\"version\": 2"),
        );
        put(&dir, "notes.txt", "not a definition, and not looked at");
        put(&dir, ".acme-cloud.json", "a half-written file");
        std::os::unix::fs::symlink(dir.join("acme-cloud.json"), dir.join("linked.json")).unwrap();
        put(
            &dir,
            "writable.json",
            &ACME.replace("acme-cloud", "writable"),
        );
        std::fs::set_permissions(
            dir.join("writable.json"),
            std::fs::Permissions::from_mode(0o664),
        )
        .unwrap();
        put(&dir, "big.json", &" ".repeat(MAX_FILE as usize + 1));

        let all = Definitions::load(&dir, me);
        assert_eq!(all.found, [acme()]);
        let why = |file: &str| {
            let found: Vec<&Unreadable> =
                all.unreadable.iter().filter(|u| u.file == file).collect();
            assert_eq!(found.len(), 1, "{file}: {:?}", all.unreadable);
            found[0].why.clone()
        };
        assert!(why("other-co.json").contains("it defines acme-cloud"));
        assert!(!why("broken.json").is_empty());
        assert!(why("later.json").contains("version 2"));
        assert!(why("linked.json").contains("not a plain file"));
        assert!(why("writable.json").contains("others can write it"));
        assert!(why("big.json").contains("more than a definition is"));
        assert_eq!(all.unreadable.len(), 6, "{:?}", all.unreadable);

        // The check an installer makes asks the same of the file and
        // nothing of whose it is.
        assert_eq!(check_file(&dir.join("acme-cloud.json")), Ok(acme()));
        assert_eq!(
            check_file(&dir.join("writable.json")).map(|d| d.vendor),
            Ok("writable".into())
        );
        for file in [
            "other-co.json",
            "broken.json",
            "later.json",
            "big.json",
            "none.json",
        ] {
            assert!(check_file(&dir.join(file)).is_err(), "{file}");
        }
        assert!(check_file(&dir).is_err());

        // Which definition an entry has: found, none, or not knowable.
        let handle = |s: &str| Handle::parse(s).unwrap();
        assert_eq!(all.of(&handle("acme-cloud/api_token")), Ok(Some(&acme())));
        assert_eq!(all.of(&handle("unheard-of/api_token")), Ok(None));
        assert_eq!(all.of(&handle("acme-cloud/password")), Ok(None));
        assert!(all.of(&handle("broken/api_token")).is_err());
        assert!(all.of(&handle("other-co/api_token")).is_err());
    }

    /// The directory is root's alone, or nothing in it is a definition.
    /// A process of the owner's that could write one could point an
    /// approved token somewhere the owner never saw.
    #[test]
    fn a_directory_or_a_file_that_is_someone_elses_holds_no_definitions() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = vendors(tmp.path());
        let me = me(&dir);
        put(&dir, "acme-cloud.json", ACME);
        let handle = Handle::parse("acme-cloud/api_token").unwrap();
        let any = Handle::parse("unheard-of/api_token").unwrap();

        // Whose it should be is someone else: nothing is found, and no
        // entry can be said to have no definition.
        let theirs = Definitions::load(&dir, me + 1);
        assert_eq!(theirs.found, []);
        assert!(theirs
            .directory
            .as_ref()
            .unwrap()
            .why
            .contains("it belongs to user"));
        assert!(theirs.of(&handle).is_err());
        assert!(theirs.of(&any).is_err());

        // A directory others can write.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        let open = Definitions::load(&dir, me);
        assert_eq!(open.found, []);
        assert!(open
            .directory
            .as_ref()
            .unwrap()
            .why
            .contains("others can write it"));
        assert!(open.of(&any).is_err());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(Definitions::load(&dir, me).found.len(), 1);

        // The directory is a link to one.
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        let linked = Definitions::load(&link, me);
        assert_eq!(linked.found, []);
        assert!(linked
            .directory
            .as_ref()
            .unwrap()
            .why
            .contains("not a directory"));
        assert!(linked.of(&any).is_err());
    }

    /// More files than are read: the ones read are used, and a vendor
    /// that was not found is not said to have no definition, since its
    /// file may be one of those nobody read.
    #[test]
    fn a_directory_with_more_files_than_are_read_is_not_read_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = vendors(tmp.path());
        let me = me(&dir);
        for n in 0..=MAX_DEFINITIONS {
            let vendor = format!("vendor-{n:03}");
            put(
                &dir,
                &format!("{vendor}.json"),
                &ACME.replace("acme-cloud", &vendor),
            );
        }
        let all = Definitions::load(&dir, me);
        assert_eq!(all.found.len(), MAX_DEFINITIONS);
        assert!(all.unreadable.is_empty());
        assert!(all
            .directory
            .as_ref()
            .unwrap()
            .why
            .contains("65 definitions"));
        let handle = |s: &str| Handle::parse(s).unwrap();
        assert!(matches!(
            all.of(&handle("vendor-000/api_token")),
            Ok(Some(_))
        ));
        // The last by name was not read; nor can any other be ruled out.
        assert!(all.of(&handle("vendor-064/api_token")).is_err());
        assert!(all.of(&handle("unheard-of/api_token")).is_err());
        // A password has no definition whatever the directory holds.
        assert_eq!(all.of(&handle("unheard-of/password")), Ok(None));
    }

    /// An approval names a definition's digest. This one was taken from the
    /// build before lookups existed: if it moves, every vendor approved
    /// before then asks for its owner again.
    #[test]
    fn a_definition_from_before_lookups_keeps_its_digest() {
        assert_eq!(
            acme().digest().to_string(),
            "f5ff01c95ee842bdf74ed0469d300d02353e75326e1b925e847824bc9021de44"
        );
    }

    pub(crate) const PARTS: &str = r#"{
        "version": 1,
        "vendor": "acme-parts",
        "name": "Acme Parts",
        "origin": "https://parts.example.com",
        "carried": "traded:/v1/oauth2/token",
        "client_id": "a-client",
        "headers": {"x-acme-client-id": "a-client", "x-acme-account": "1107"},
        "lookups": ["GET /v4/orders?from&page", "GET /v4/orders/*"]
    }"#;

    fn parts(edit: impl FnOnce(&mut serde_json::Value)) -> Result<Definition, Invalid> {
        let mut value: serde_json::Value = serde_json::from_str(PARTS).unwrap();
        edit(&mut value);
        Definition::parse(&value.to_string())
    }

    #[test]
    fn a_definition_for_lookups_alone_describes_an_entry_with_those_reads() {
        let d = parts(|_| {}).unwrap();
        assert!(d.invoices().is_none());
        let entry = Entry::make(d.entry(None).unwrap(), EntryId([1; 16]), 5).unwrap();
        let listed: Vec<String> = entry.uses.iter().map(Use::to_string).collect();
        assert_eq!(listed, ["GET /v4/orders?from&page", "GET /v4/orders/*"]);
        assert!(d.describes(&entry));
        // Where the secret is traded is the entry's as well as the
        // definition's: one sealed for another path is another entry.
        let mut elsewhere = entry.clone();
        elsewhere.carried = Some(Carried::parse("traded:/v1/other").unwrap());
        assert!(!d.describes(&elsewhere));
        assert_ne!(elsewhere.binding(), entry.binding());
        // And what the lookups carry is what was approved.
        let other = parts(|v| v["headers"]["x-acme-account"] = "2".into()).unwrap();
        assert_ne!(other.digest(), d.digest());
    }

    #[test]
    fn lookups_stand_beside_a_vendors_invoices() {
        let d = with(|v| v["lookups"] = serde_json::json!(["GET /v2/balance"])).unwrap();
        let entry = Entry::make(d.entry(None).unwrap(), EntryId([1; 16]), 5).unwrap();
        assert_eq!(entry.uses.len(), 3);
        assert!(entry.admits(Method::Get, "/v2/balance"));
        assert!(d.invoices().is_some());
    }

    #[test]
    fn a_definition_of_lookups_that_could_do_more_than_read_is_refused() {
        type Edit = fn(&mut serde_json::Value);
        let refused: [(&str, Edit); 14] = [
            ("nothing to do", |v| {
                v.as_object_mut().unwrap().remove("lookups");
            }),
            ("a write", |v| {
                v["lookups"] = serde_json::json!(["POST /v4/orders"])
            }),
            ("a host", |v| {
                v["lookups"] = serde_json::json!(["GET //evil.example.net/x"])
            }),
            ("no client", |v| {
                v.as_object_mut().unwrap().remove("client_id");
            }),
            ("a client and a bearer", |v| v["carried"] = "bearer".into()),
            ("a wildcard to trade at", |v| {
                v["carried"] = "traded:/v1/*".into()
            }),
            ("nowhere to trade at", |v| v["carried"] = "traded:/".into()),
            ("another host to trade at", |v| {
                v["carried"] = "traded://evil.example.net/x".into()
            }),
            ("a second authorization", |v| {
                v["headers"]["authorization"] = "Bearer x".into()
            }),
            ("a host header", |v| v["headers"]["host"] = "x".into()),
            ("a name in capitals", |v| {
                v["headers"]["X-Acme"] = "x".into()
            }),
            ("a line break", |v| v["headers"]["x-a"] = "x\r\ny: z".into()),
            ("half of invoices", |v| {
                v["file"] = serde_json::json!({"path": "/v4/invoices/{id}"})
            }),
            ("a name on a statement and no invoices", |v| {
                v["descriptors"] = serde_json::json!(["ACME PARTS"])
            }),
        ];
        for (what, edit) in refused {
            assert!(parts(edit).is_err(), "{what}");
        }
        // Invoices are fetched with the stored token and nothing else.
        assert!(with(|v| v["headers"] = serde_json::json!({"x-a": "b"})).is_err());
        assert!(with(|v| {
            v["carried"] = "traded:/v1/token".into();
            v["client_id"] = "a".into();
        })
        .is_err());
        // The key's own header is not a fixed one's.
        assert!(parts(|v| {
            v["carried"] = "header:x-acme-account".into();
            v.as_object_mut().unwrap().remove("client_id");
        })
        .is_err());
    }

    pub(crate) const SIGNS: &str = r#"{
        "version": 1,
        "vendor": "acme-aws",
        "name": "Acme on AWS",
        "origin": "https://invoicing.example.com",
        "hops": ["*.files.example.com"],
        "aws": {"account": "123456789012", "access_key_id": "AKIAEXAMPLE1234567"},
        "descriptors": ["ACME*AWS"],
        "charged": "next_month"
    }"#;

    fn signs(edit: impl FnOnce(&mut serde_json::Value)) -> Result<Definition, Invalid> {
        let mut value: serde_json::Value = serde_json::from_str(SIGNS).unwrap();
        edit(&mut value);
        Definition::parse(&value.to_string())
    }

    #[test]
    fn a_definition_that_signs_is_for_a_signing_key_and_one_request() {
        let d = signs(|_| {}).unwrap();
        assert!(d.has_invoices());
        let entry = Entry::make(d.entry(None).unwrap(), EntryId([1; 16]), 5).unwrap();
        assert_eq!(entry.handle.to_string(), "acme-aws/signing_key");
        assert_eq!(entry.carried, None);
        let uses: Vec<String> = entry.uses.iter().map(Use::to_string).collect();
        assert_eq!(uses, ["POST /"]);
        assert!(d.describes(&entry));
        type Edit = fn(&mut serde_json::Value);
        let refused: [(&str, Edit); 9] = [
            ("a token as well", |v| v["carried"] = "bearer".into()),
            ("a short account", |v| v["aws"]["account"] = "1234".into()),
            ("a session's key", |v| {
                v["aws"]["access_key_id"] = "ASIAEXAMPLE1234567".into()
            }),
            ("a line in the key's id", |v| {
                v["aws"]["access_key_id"] = "AKIAEXAMPLE12345\n7".into()
            }),
            ("nowhere for its files", |v| {
                v.as_object_mut().unwrap().remove("hops");
            }),
            ("no month it is charged in", |v| {
                v.as_object_mut().unwrap().remove("charged");
            }),
            ("no name on a statement", |v| {
                v.as_object_mut().unwrap().remove("descriptors");
            }),
            ("a lookup", |v| v["lookups"] = serde_json::json!(["GET /x"])),
            ("a list of its own", |v| {
                v["file"] = serde_json::json!({"path": "/v4/invoices/{id}"})
            }),
        ];
        for (what, edit) in refused {
            assert!(signs(edit).is_err(), "{what}");
        }
        // And a definition with neither is not one.
        assert!(with(|v| {
            v.as_object_mut().unwrap().remove("carried");
        })
        .is_err());
    }
}
