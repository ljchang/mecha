//! Fetching a vendor's invoices for one month, by its definition.
//!
//! The caller names a vendor and a month. Everything else comes from the
//! definition root placed ([`crate::definition`]) and the entry the owner
//! approved for it: the host, the two requests, and where an invoice's
//! id, month and amount are in the answer. Nothing here is a vendor's
//! code, and nothing a vendor answers chooses a request, except an
//! invoice's id, which goes into one path as one plain segment.
//!
//! **One definition, read once, decides both what is asked and what the
//! approval has to be for.** The digest every request is checked against
//! is the digest of the definition whose requests are being made. So a
//! fetch runs to its end by the definition the owner approved, a file
//! replaced part way through cannot steer it, and the next fetch, which
//! reads the new file, is refused until the owner has looked again.
//!
//! **What cannot be known is never "no invoice".** A list that could not
//! be read, an invoice in it with no month, a list still going when the
//! last page allowed was read: each is a refusal. `Ok` with nothing in
//! it means the whole list was read and no invoice is for that month.

use crate::attach::{Limits, Net};
use crate::definition::Invoices;
use crate::entry::{Handle, Invalid, Kind, Method};
use crate::service::{NotSent, Service};
use crate::store::Refusal;
use serde::{Deserialize, Serialize};
use std::fmt;

/// The most invoices one vendor is fetched for one month. A vendor that
/// lists more is not one this reads right, and the owner is told.
pub const MAX_INVOICES: usize = 4;

/// The largest invoice file. Under what mecha saves from one tool result
/// (25 MB), and with [`MAX_INVOICES`] it bounds what one answer carries.
pub const MAX_FILE: usize = 8 << 20;

/// How long one whole fetch may take, every page and every file. A
/// caller waits this long and no longer.
pub const BUDGET: std::time::Duration = std::time::Duration::from_secs(240);

/// A calendar month.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Period {
    year: u16,
    month: u8,
}

impl Period {
    pub fn new(year: u16, month: u8) -> Result<Period, Invalid> {
        if !(2000..=2999).contains(&year) || !(1..=12).contains(&month) {
            return Err(Invalid(format!(
                "{year:04}-{month:02} is not a month: a year from 2000 and a month from 01 to 12"
            )));
        }
        Ok(Period { year, month })
    }

    pub(crate) fn year(self) -> u16 {
        self.year
    }

    pub(crate) fn month(self) -> u8 {
        self.month
    }

    /// `YYYY-MM`, and only that.
    pub fn parse(s: &str) -> Result<Period, Invalid> {
        let bad = || Invalid(format!("{s:?} is not a month: it is written YYYY-MM"));
        let b = s.as_bytes();
        if b.len() != 7 || b[4] != b'-' || !b.iter().all(|c| c.is_ascii_digit() || *c == b'-') {
            return Err(bad());
        }
        let year = s[..4].parse().map_err(|_| bad())?;
        let month = s[5..].parse().map_err(|_| bad())?;
        Period::new(year, month)
    }

    /// The month before this one, or `None` before the first there is.
    pub fn before(self) -> Option<Period> {
        match self.month {
            1 => Period::new(self.year - 1, 12).ok(),
            month => Period::new(self.year, month - 1).ok(),
        }
    }

    /// The month a vendor's text for an invoice states: it starts
    /// `YYYY-MM`, a real month, and what follows is not another digit.
    /// `None` for text that states no month this reads, which is not the
    /// same as stating another month.
    fn read(text: &str) -> Option<Period> {
        let month = Period::parse(text.get(..7)?).ok()?;
        let more = text[7..].starts_with(|c: char| c.is_ascii_digit());
        (!more).then_some(month)
    }
}

impl fmt::Display for Period {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}", self.year, self.month)
    }
}

impl std::str::FromStr for Period {
    type Err = Invalid;
    fn from_str(s: &str) -> Result<Period, Invalid> {
        Period::parse(s)
    }
}

impl Serialize for Period {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Period {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Period, D::Error> {
        let text = String::deserialize(d)?;
        Period::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// Which invoices a fetch is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// The invoices for this month.
    Invoiced(Period),
    /// The invoices a charge in this month pays for: this month's or the
    /// one before's, as the vendor's definition says.
    Charged(Period),
}

/// One invoice as fetched. Everything in it came from the vendor.
#[derive(Clone, PartialEq, Eq)]
pub struct Invoice {
    /// The vendor's id for it: a plain path segment, checked.
    pub id: String,
    pub period: Period,
    /// Its total in hundredths, when the list states one this reads.
    /// `None` is "not read", never zero.
    pub amount_cents: Option<i64>,
    /// The file. It starts `%PDF-`.
    pub file: Vec<u8>,
}

impl fmt::Debug for Invoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invoice")
            .field("id", &self.id)
            .field("period", &self.period)
            .field("amount_cents", &self.amount_cents)
            .field("file", &format_args!("{} bytes", self.file.len()))
            .finish()
    }
}

/// How much of each answer is read, and how long a hop may take.
#[derive(Debug, Clone, Copy)]
pub struct FetchLimits {
    pub list: Limits,
    pub file: Limits,
}

impl Default for FetchLimits {
    fn default() -> FetchLimits {
        let hop = std::time::Duration::from_secs(30);
        FetchLimits {
            list: Limits {
                max_bytes: 2 << 20,
                hop,
            },
            file: Limits {
                max_bytes: MAX_FILE,
                hop,
            },
        }
    }
}

/// Why nothing was fetched. No variant holds a value or more of an
/// answer than a status and a count. One holds text a vendor chose: a
/// request that was not sent names its host, which for a redirect is
/// the vendor's. So what crosses the socket is [`NotFetched::crossing`],
/// which holds nothing of a vendor's but an invoice's id, a plain
/// segment checked where it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotFetched {
    /// The vendor has no definition, so there is nothing to fetch by.
    NoDefinition(String),
    /// Its definition is for lookups and says nothing of invoices.
    NoInvoices(String),
    /// The entry would not be used, or a request would not be sent.
    NotSent(NotSent),
    /// The list answered with something other than 200.
    ListStatus(u16),
    /// AWS refused a signed request, for a reason in a closed list.
    AwsRefused(&'static str),
    /// The list's answer is not what the definition says it is.
    ListUnreadable(&'static str),
    /// The last page the definition allows still had invoices on it, so
    /// the list goes on: there may be an invoice for the month further
    /// on, whatever was found so far.
    ListNotReadWhole { pages: u32 },
    /// More invoices for the month than one vendor is fetched for.
    /// `found` is how many had been read when the count passed the
    /// limit, not how many the vendor has.
    TooMany { found: usize },
    /// An invoice's file answered with something other than 200.
    FileStatus { id: String, status: u16 },
    /// What came back for an invoice is not a PDF.
    NotAPdf { id: String },
    /// The whole fetch did not finish inside [`BUDGET`].
    TookTooLong,
    /// The charge is in the first month there is, and the vendor is
    /// charged a month on.
    NoMonthBefore(Period),
}

impl fmt::Display for NotFetched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotFetched::NoDefinition(vendor) => {
                write!(
                    f,
                    "{vendor} has no definition, so there is nothing to fetch by"
                )
            }
            NotFetched::NoInvoices(vendor) => {
                write!(
                    f,
                    "{vendor}'s definition does not say how invoices are fetched"
                )
            }
            NotFetched::NotSent(why) => write!(f, "{why}"),
            NotFetched::ListStatus(status) => {
                write!(
                    f,
                    "the vendor answered the list of invoices with status {status}"
                )
            }
            NotFetched::AwsRefused(why) => write!(f, "AWS refused the request: {why}"),
            NotFetched::ListUnreadable(why) => write!(
                f,
                "the vendor's list of invoices is not what its definition describes: {why}"
            ),
            NotFetched::ListNotReadWhole { pages } => write!(
                f,
                "the list of invoices goes on past the {pages} pages the definition allows, \
                 so not every invoice for that month may have been read"
            ),
            NotFetched::TooMany { found } => write!(
                f,
                "the vendor lists at least {found} invoices for that month, and at most \
                 {MAX_INVOICES} are fetched"
            ),
            NotFetched::FileStatus { id, status } => {
                write!(f, "the vendor answered invoice {id} with status {status}")
            }
            NotFetched::NotAPdf { id } => {
                write!(f, "what the vendor sent for invoice {id} is not a PDF")
            }
            NotFetched::TookTooLong => write!(
                f,
                "the fetch did not finish in {} seconds and was stopped",
                BUDGET.as_secs()
            ),
            NotFetched::NoMonthBefore(month) => write!(
                f,
                "a charge in {month} is for the month before, and there is none this reads"
            ),
        }
    }
}

impl std::error::Error for NotFetched {}

impl NotFetched {
    /// The words for a person that cross the socket: `Display`, except
    /// that a request that was not sent is said in fixed words
    /// ([`crate::attach::Refused::in_fixed_words`]).
    pub fn crossing(&self) -> String {
        match self {
            NotFetched::NotSent(NotSent::Request(refused)) => refused.in_fixed_words(),
            other => other.to_string(),
        }
    }
}

/// An invoice in the list, before its file is fetched.
struct Listed {
    id: String,
    amount_cents: Option<i64>,
}

/// A total as hundredths: `12`, `12.5` or `12.50`, as a number or as
/// text. Anything else is not read.
pub(crate) fn cents(value: &serde_json::Value) -> Option<i64> {
    let text = match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => number.to_string(),
        _ => return None,
    };
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text.as_str()),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let plain = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || whole.len() > 12 || part.len() > 2 || !plain(whole) || !plain(part) {
        return None;
    }
    let part = format!("{part:0<2}");
    Some(sign * (whole.parse::<i64>().ok()? * 100 + part.parse::<i64>().ok()?))
}

/// The invoices on one page of the list that are for `period`, and how
/// many invoices the page had.
fn read_page(
    invoices: &Invoices<'_>,
    period: Period,
    body: &[u8],
) -> Result<(Vec<Listed>, usize), NotFetched> {
    let list = invoices.list;
    let answer: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| NotFetched::ListUnreadable("it is not JSON"))?;
    let items = answer
        .pointer(&list.items)
        .and_then(|items| items.as_array())
        .ok_or(NotFetched::ListUnreadable("there is no list where it says"))?;
    let mut found = Vec::new();
    for item in items {
        // An invoice whose month cannot be read might be the one asked
        // for. That is not "no invoice".
        let month = item
            .pointer(&list.period)
            .and_then(|month| month.as_str())
            .ok_or(NotFetched::ListUnreadable(
                "an invoice has no month where it says",
            ))?;
        // Text that is no month at all is not another month. A vendor
        // whose dates this cannot read has not been found to have no
        // invoice.
        let stated = Period::read(month).ok_or(NotFetched::ListUnreadable(
            "an invoice's month is not written YYYY-MM",
        ))?;
        if stated != period {
            continue;
        }
        let id = match item.pointer(&list.id) {
            Some(serde_json::Value::String(id)) => id.clone(),
            Some(serde_json::Value::Number(id)) => id.to_string(),
            _ => {
                return Err(NotFetched::ListUnreadable(
                    "an invoice has no id where it says",
                ))
            }
        };
        // Checked here, where it is read: it goes into a path.
        if invoices.file_target(&id).is_none() {
            return Err(NotFetched::ListUnreadable(
                "an invoice's id is not a plain path segment",
            ));
        }
        let amount_cents = list
            .amount
            .as_ref()
            .and_then(|at| item.pointer(at))
            .and_then(cents);
        found.push(Listed { id, amount_cents });
    }
    Ok((found, items.len()))
}

impl Service {
    /// Fetches a vendor's invoices for one month.
    ///
    /// `Ok` with none means the vendor's whole list was read and has no
    /// invoice for that month. Each request is one the approved entry
    /// lists, is counted as a use, and goes where [`Service::attach`]
    /// would send it.
    ///
    /// The socket's `Request::Fetch` is this, behind who may ask and a
    /// bound on the whole of it ([`Service::fetched`]).
    pub async fn fetch(
        &self,
        net: &Net,
        vendor: &str,
        period: Period,
        limits: &FetchLimits,
    ) -> Result<Vec<Invoice>, NotFetched> {
        self.fetch_as(net, vendor, Which::Invoiced(period), limits)
            .await
    }

    /// The same, for the month's invoices or for the invoices a charge
    /// in the month pays for. Which month that is comes from the one
    /// definition this reads, as everything else it asks does.
    pub async fn fetch_as(
        &self,
        net: &Net,
        vendor: &str,
        which: Which,
        limits: &FetchLimits,
    ) -> Result<Vec<Invoice>, NotFetched> {
        let no_definition = || NotFetched::NoDefinition(vendor.to_string());
        // A name that is no vendor's has no definition. Which kind of key
        // it has is the definition's to say.
        let named = Handle::new(vendor, Kind::ApiToken).map_err(|_| no_definition())?;
        // Read once. This one definition is what is asked with, and its
        // digest is what the approval must be for, on every request.
        let definitions = self.definitions();
        let definition = definitions
            .of(&named)
            .map_err(|unreadable| {
                NotFetched::NotSent(NotSent::Entry(Refusal::Unreadable(unreadable)))
            })?
            .ok_or_else(no_definition)?;
        let handle = definition.handle().map_err(|_| no_definition())?;
        let approved_for = definition.digest();
        if !definition.has_invoices() {
            return Err(NotFetched::NoInvoices(vendor.to_string()));
        }
        let period = match which {
            Which::Invoiced(period) => period,
            Which::Charged(month) => definition
                .invoiced(month)
                .ok_or(NotFetched::NoMonthBefore(month))?,
        };
        if let Some(aws) = &definition.aws {
            return self
                .fetch_aws(net, &handle, &approved_for, aws, period, limits)
                .await;
        }
        let by = definition
            .invoices()
            .ok_or_else(|| NotFetched::NoInvoices(vendor.to_string()))?;

        let pages = by.list.pages.as_ref().map_or(1, |pages| pages.max);
        let mut listed: Vec<Listed> = Vec::new();
        for page in 1..=pages {
            let answer = self
                .attach_for(
                    net,
                    &handle,
                    &approved_for,
                    Method::Get,
                    &by.list_target(page),
                    &limits.list,
                )
                .await
                .map_err(NotFetched::NotSent)?;
            if answer.status != 200 {
                return Err(NotFetched::ListStatus(answer.status));
            }
            let (found, on_page) = read_page(&by, period, &answer.body)?;
            // A list that moves while it is read shows an invoice on two
            // pages, and a vendor that ignores the page shows every one
            // on each. An invoice is one invoice: the first is kept.
            for invoice in found {
                if !listed.iter().any(|kept| kept.id == invoice.id) {
                    listed.push(invoice);
                }
            }
            if listed.len() > MAX_INVOICES {
                return Err(NotFetched::TooMany {
                    found: listed.len(),
                });
            }
            if on_page == 0 {
                break;
            }
            // A list with no pages is whole by its definition. One with
            // pages is whole when a page comes back empty, and only
            // then: an invoice found before the last page allowed does
            // not say there is no other further on, and part of a month
            // is not handed over as the month.
            if page == pages && by.list.pages.is_some() {
                return Err(NotFetched::ListNotReadWhole { pages });
            }
        }

        let mut invoices = Vec::with_capacity(listed.len());
        for Listed { id, amount_cents } in listed {
            let target = by.file_target(&id).ok_or(NotFetched::ListUnreadable(
                "an invoice's id is not a plain path segment",
            ))?;
            let answer = self
                .attach_for(
                    net,
                    &handle,
                    &approved_for,
                    Method::Get,
                    &target,
                    &limits.file,
                )
                .await
                .map_err(NotFetched::NotSent)?;
            if answer.status != 200 {
                return Err(NotFetched::FileStatus {
                    id,
                    status: answer.status,
                });
            }
            // The bytes say what it is; a header only claims.
            if !answer.body.starts_with(b"%PDF-") {
                return Err(NotFetched::NotAPdf { id });
            }
            invoices.push(Invoice {
                id,
                period,
                amount_cents,
                file: answer.body,
            });
        }
        Ok(invoices)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::definition::Definition;
    use crate::proto::{Request, Response};
    use crate::seal::{Key, Secret};
    use crate::store::Store;
    use std::net::IpAddr;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const CANARY: &str = "canary-9d2e77c0ffee4b1a";
    pub(crate) const OWNER: u32 = 4242;
    const LOCAL: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    /// A made-up vendor on loopback. `reply` answers a request's target
    /// with a status and a body; every request is kept, with the
    /// `Authorization` header it came with.
    pub(crate) struct Vendor {
        pub(crate) port: u16,
        seen: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl Vendor {
        pub(crate) fn targets(&self) -> Vec<String> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .map(|(t, _)| t.clone())
                .collect()
        }
    }

    pub(crate) async fn vendor(
        reply: impl Fn(&str) -> (u16, Vec<u8>) + Send + Sync + 'static,
    ) -> Vendor {
        slow_vendor(|_| std::time::Duration::ZERO, reply).await
    }

    /// The same, slow about what `slow` says: asked as a request
    /// arrives, and waited out without holding a thread, so the delay
    /// is the same however few threads a test is given.
    pub(crate) async fn slow_vendor(
        slow: impl Fn(&str) -> std::time::Duration + Send + Sync + 'static,
        reply: impl Fn(&str) -> (u16, Vec<u8>) + Send + Sync + 'static,
    ) -> Vendor {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let reply = Arc::new(reply);
        let slow = Arc::new(slow);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (log, reply, slow) = (log.clone(), reply.clone(), slow.clone());
                tokio::spawn(async move {
                    let mut bytes = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => bytes.extend_from_slice(&buf[..n]),
                        }
                    }
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let mut lines = text.split("\r\n");
                    let target = lines
                        .next()
                        .and_then(|first| first.split(' ').nth(1))
                        .unwrap_or_default()
                        .to_string();
                    let key = lines
                        .filter_map(|l| l.split_once(": "))
                        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                        .map(|(_, value)| value.to_string())
                        .unwrap_or_default();
                    let wait = slow(&target);
                    if !wait.is_zero() {
                        tokio::time::sleep(wait).await;
                    }
                    let (status, body) = reply(&target);
                    log.lock().unwrap().push((target, key));
                    let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        Vendor { port, seen }
    }

    fn net() -> Net {
        Net::fixed(vec![("api.example.com", LOCAL)])
    }

    fn handle() -> Handle {
        Handle::parse("acme-cloud/api_token").unwrap()
    }

    pub(crate) fn place(dir: &Path, text: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let beside = dir.join(".acme-cloud.json.new");
        std::fs::write(&beside, text).unwrap();
        std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::rename(&beside, dir.join("acme-cloud.json")).unwrap();
    }

    /// The fixture's definition, pointed at the made-up vendor's port.
    pub(crate) fn text(port: u16, edit: impl FnOnce(&mut serde_json::Value)) -> String {
        let mut value: serde_json::Value =
            serde_json::from_str(crate::definition::tests::ACME).unwrap();
        value["origin"] = format!("https://api.example.com:{port}").into();
        edit(&mut value);
        value.to_string()
    }

    /// A vault with that definition in place and no entry.
    fn vault(tmp: &Path, definition: &str) -> (Service, Definition, PathBuf) {
        let dir = tmp.join("vendors");
        place(&dir, definition);
        let me = std::fs::metadata(&dir).unwrap().uid();
        let store = Store::open(&tmp.join("vault"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
        let service = Service::new(store, OWNER).unwrap().vendors(dir.clone(), me);
        (service, Definition::parse(definition).unwrap(), dir)
    }

    fn add(s: &Service, definition: &Definition) -> crate::entry::Entry {
        let request = Request::Add {
            entry: definition.entry(None).unwrap(),
            secret_len: CANARY.len(),
        };
        let secret = Secret::new(CANARY.as_bytes().to_vec()).unwrap();
        match s.answer(OWNER, request, Some(secret)) {
            Response::Added { entry } => entry,
            other => panic!("not added: {other:?}"),
        }
    }

    fn approve(s: &Service, entry: &crate::entry::Entry, definition: &Definition) {
        let request = Request::Approve {
            handle: handle(),
            shown: entry.binding(),
            definition: Some(definition.digest()),
        };
        assert!(matches!(
            s.answer(0, request, None),
            Response::Approved { .. }
        ));
    }

    /// A vault whose entry for the made-up vendor is approved.
    fn approved(
        tmp: &Path,
        port: u16,
        edit: impl FnOnce(&mut serde_json::Value),
    ) -> (Service, Definition, PathBuf) {
        let (s, definition, dir) = vault(tmp, &text(port, edit));
        let entry = add(&s, &definition);
        approve(&s, &entry, &definition);
        (s, definition, dir)
    }

    /// A vault owned by `owner` that reaches the made-up vendor, its
    /// entry for it approved. Opened again over the same directory, it
    /// holds the entry and the approval it had.
    pub(crate) fn ready(tmp: &Path, port: u16, owner: u32) -> Service {
        let written = text(port, |_| {});
        let dir = tmp.join("vendors");
        place(&dir, &written);
        let me = std::fs::metadata(&dir).unwrap().uid();
        let store = Store::open(&tmp.join("vault"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
        let s = Service::new(store, owner)
            .unwrap()
            .vendors(dir, me)
            .reaching(net(), limits());
        let definition = Definition::parse(&written).unwrap();
        let request = Request::Add {
            entry: definition.entry(None).unwrap(),
            secret_len: CANARY.len(),
        };
        let secret = Secret::new(CANARY.as_bytes().to_vec()).unwrap();
        if let Response::Added { entry } = s.answer(owner, request, Some(secret)) {
            approve(&s, &entry, &definition);
        }
        s
    }

    fn uses(s: &Service) -> u64 {
        match s.answer(OWNER, Request::Get { handle: handle() }, None) {
            Response::Entry { listed } => listed.counters.uses,
            other => panic!("{other:?}"),
        }
    }

    fn limits() -> FetchLimits {
        let hop = std::time::Duration::from_secs(5);
        FetchLimits {
            list: Limits {
                max_bytes: 1 << 16,
                hop,
            },
            file: Limits {
                max_bytes: 1 << 16,
                hop,
            },
        }
    }

    fn november() -> Period {
        Period::parse("2026-11").unwrap()
    }

    pub(crate) fn json(value: serde_json::Value) -> (u16, Vec<u8>) {
        (200, value.to_string().into_bytes())
    }

    /// Three pages: two invoices for November among others, then nothing.
    fn two_in_november(target: &str) -> (u16, Vec<u8>) {
        match target {
            "/v2/invoices?per_page=100&page=1" => json(serde_json::json!({"invoices": [
                {"invoice_uuid": "inv-12", "invoice_period": "2026-12", "amount": "3.00"},
                {"invoice_uuid": "inv-11a", "invoice_period": "2026-11", "amount": "41.07"},
            ]})),
            "/v2/invoices?per_page=100&page=2" => json(serde_json::json!({"invoices": [
                {"invoice_uuid": 1107, "invoice_period": "2026-11-30T00:00:00Z", "amount": 12.5},
                {"invoice_uuid": "inv-10", "invoice_period": "2026-10", "amount": "9"},
            ]})),
            "/v2/invoices?per_page=100&page=3" => json(serde_json::json!({"invoices": []})),
            "/v2/invoices/inv-11a/pdf" => (200, b"%PDF-1.7 the first".to_vec()),
            "/v2/invoices/1107/pdf" => (200, b"%PDF-1.7 the second".to_vec()),
            _ => (404, b"no".to_vec()),
        }
    }

    #[tokio::test]
    async fn a_months_invoices_are_fetched_by_the_definition_with_the_token_on_each_request() {
        let v = vendor(two_in_november).await;
        let tmp = tempfile::tempdir().unwrap();
        let (s, _, _) = approved(tmp.path(), v.port, |_| {});

        let fetched = s
            .fetch(&net(), "acme-cloud", november(), &limits())
            .await
            .unwrap();
        assert_eq!(
            fetched,
            [
                Invoice {
                    id: "inv-11a".into(),
                    period: november(),
                    amount_cents: Some(4107),
                    file: b"%PDF-1.7 the first".to_vec(),
                },
                Invoice {
                    id: "1107".into(),
                    period: november(),
                    amount_cents: Some(1250),
                    file: b"%PDF-1.7 the second".to_vec(),
                },
            ]
        );
        // The list to its end, then each file: the requests the entry
        // lists, in the definition's words, and nothing else.
        assert_eq!(
            v.targets(),
            [
                "/v2/invoices?per_page=100&page=1",
                "/v2/invoices?per_page=100&page=2",
                "/v2/invoices?per_page=100&page=3",
                "/v2/invoices/inv-11a/pdf",
                "/v2/invoices/1107/pdf",
            ]
        );
        // The token was on every one, each is counted as a use, and it
        // is in nothing that came back.
        let seen = v.seen.lock().unwrap().clone();
        assert!(
            seen.iter()
                .all(|(_, key)| key == &format!("Bearer {CANARY}")),
            "{seen:?}"
        );
        assert_eq!(uses(&s), 5);
        assert!(!format!("{fetched:?}").contains(CANARY));

        // A month the whole list has nothing for: read to its end, and
        // that is an answer.
        let none = s
            .fetch(
                &net(),
                "acme-cloud",
                Period::parse("2026-09").unwrap(),
                &limits(),
            )
            .await;
        assert_eq!(none, Ok(vec![]));
        assert_eq!(uses(&s), 8);
    }

    /// Each of these is a vendor answering something the definition does
    /// not describe. None of them is "there is no invoice".
    #[tokio::test]
    async fn what_cannot_be_known_is_never_no_invoice() {
        type Reply = fn(&str) -> (u16, Vec<u8>);
        let cases: Vec<(&str, Reply, NotFetched)> = vec![
            (
                "the list refuses",
                |_| (500, b"a page of the vendor's own words".to_vec()),
                NotFetched::ListStatus(500),
            ),
            (
                "the list is a web page",
                |_| (200, b"<html>sign in</html>".to_vec()),
                NotFetched::ListUnreadable("it is not JSON"),
            ),
            (
                "the list is somewhere else in the answer",
                |_| json(serde_json::json!({"data": []})),
                NotFetched::ListUnreadable("there is no list where it says"),
            ),
            (
                "an invoice with no month",
                |_| json(serde_json::json!({"invoices": [{"invoice_uuid": "a"}]})),
                NotFetched::ListUnreadable("an invoice has no month where it says"),
            ),
            (
                "an invoice whose month is written another way",
                |target| match target {
                    "/v2/invoices?per_page=100&page=1" => json(serde_json::json!({"invoices": [
                        {"invoice_uuid": "a", "invoice_period": "30/11/2026"}
                    ]})),
                    _ => json(serde_json::json!({"invoices": []})),
                },
                NotFetched::ListUnreadable("an invoice's month is not written YYYY-MM"),
            ),
            (
                "an invoice whose month is a number of seconds",
                |target| match target {
                    "/v2/invoices?per_page=100&page=1" => json(serde_json::json!({"invoices": [
                        {"invoice_uuid": "a", "invoice_period": "1762000000"}
                    ]})),
                    _ => json(serde_json::json!({"invoices": []})),
                },
                NotFetched::ListUnreadable("an invoice's month is not written YYYY-MM"),
            ),
            (
                "an invoice for the month with no id",
                |_| json(serde_json::json!({"invoices": [{"invoice_period": "2026-11"}]})),
                NotFetched::ListUnreadable("an invoice has no id where it says"),
            ),
            (
                "an id that would be another path",
                |_| {
                    json(serde_json::json!({"invoices": [
                        {"invoice_uuid": "../../account/keys", "invoice_period": "2026-11"}
                    ]}))
                },
                NotFetched::ListUnreadable("an invoice's id is not a plain path segment"),
            ),
            (
                "a list still going at the last page allowed",
                |_| {
                    json(serde_json::json!({"invoices": [
                        {"invoice_uuid": "old", "invoice_period": "2026-01"}
                    ]}))
                },
                NotFetched::ListNotReadWhole { pages: 3 },
            ),
            (
                "a list still going at the last page allowed, with one found",
                |target| match target {
                    "/v2/invoices?per_page=100&page=1" => json(serde_json::json!({"invoices": [
                        {"invoice_uuid": "a", "invoice_period": "2026-11"}
                    ]})),
                    _ => json(serde_json::json!({"invoices": [
                        {"invoice_uuid": "old", "invoice_period": "2026-01"}
                    ]})),
                },
                NotFetched::ListNotReadWhole { pages: 3 },
            ),
            (
                "more invoices for the month than are fetched",
                |target| match target {
                    "/v2/invoices?per_page=100&page=1" => json(serde_json::json!({"invoices": [
                        {"invoice_uuid": "a", "invoice_period": "2026-11"},
                        {"invoice_uuid": "b", "invoice_period": "2026-11"},
                        {"invoice_uuid": "c", "invoice_period": "2026-11"},
                        {"invoice_uuid": "d", "invoice_period": "2026-11"},
                        {"invoice_uuid": "e", "invoice_period": "2026-11"},
                    ]})),
                    _ => (200, b"%PDF-1.7".to_vec()),
                },
                NotFetched::TooMany { found: 5 },
            ),
            (
                "the file is gone",
                |target| match target {
                    "/v2/invoices?per_page=100&page=1" => json(serde_json::json!({"invoices": [
                        {"invoice_uuid": "a", "invoice_period": "2026-11"}
                    ]})),
                    t if t.contains("page=") => json(serde_json::json!({"invoices": []})),
                    _ => (404, b"no".to_vec()),
                },
                NotFetched::FileStatus {
                    id: "a".into(),
                    status: 404,
                },
            ),
            (
                "the file is a sign-in page",
                |target| match target {
                    "/v2/invoices?per_page=100&page=1" => json(serde_json::json!({"invoices": [
                        {"invoice_uuid": "a", "invoice_period": "2026-11"}
                    ]})),
                    t if t.contains("page=") => json(serde_json::json!({"invoices": []})),
                    _ => (200, b"<html>sign in</html>".to_vec()),
                },
                NotFetched::NotAPdf { id: "a".into() },
            ),
        ];
        for (what, reply, want) in cases {
            let v = vendor(reply).await;
            let tmp = tempfile::tempdir().unwrap();
            let (s, _, _) = approved(tmp.path(), v.port, |_| {});
            let got = s.fetch(&net(), "acme-cloud", november(), &limits()).await;
            assert_eq!(got, Err(want.clone()), "{what}");
            // What is said holds no words of the vendor's.
            let said = format!("{want} {want:?}");
            assert!(
                !said.contains("sign in") && !said.contains("own words"),
                "{said}"
            );
            // The refused id never became a request.
            assert!(v.targets().iter().all(|t| !t.contains("account")), "{what}");
        }
    }

    /// A list with no pages is whole by its definition: one request.
    /// A list that moved between two pages shows an invoice twice, and
    /// it is fetched once.
    #[tokio::test]
    async fn an_invoice_listed_on_two_pages_is_one_invoice() {
        let v = vendor(|target| match target {
            "/v2/invoices?per_page=100&page=1" => json(serde_json::json!({"invoices": [
                {"invoice_uuid": "inv-11", "invoice_period": "2026-11", "amount": "41.07"},
            ]})),
            "/v2/invoices?per_page=100&page=2" => json(serde_json::json!({"invoices": [
                {"invoice_uuid": "inv-11", "invoice_period": "2026-11", "amount": "41.07"},
                {"invoice_uuid": "inv-10", "invoice_period": "2026-10", "amount": "9"},
            ]})),
            "/v2/invoices?per_page=100&page=3" => json(serde_json::json!({"invoices": []})),
            "/v2/invoices/inv-11/pdf" => (200, b"%PDF-1.7 the one".to_vec()),
            _ => (404, b"no".to_vec()),
        })
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let (s, _, _) = approved(tmp.path(), v.port, |_| {});
        let fetched = s
            .fetch(&net(), "acme-cloud", november(), &limits())
            .await
            .unwrap();
        assert_eq!(fetched.len(), 1);
        let files = v
            .targets()
            .iter()
            .filter(|target| target.ends_with("/pdf"))
            .count();
        assert_eq!(files, 1, "the file was asked for once");
    }

    #[tokio::test]
    async fn a_list_with_no_pages_is_one_request() {
        let v = vendor(|target| match target {
            "/v2/invoices?per_page=100" => json(serde_json::json!({"invoices": [
                {"invoice_uuid": "old", "invoice_period": "2026-01"}
            ]})),
            _ => (404, b"no".to_vec()),
        })
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let (s, _, _) = approved(tmp.path(), v.port, |d| {
            d["list"].as_object_mut().unwrap().remove("pages");
        });
        let got = s.fetch(&net(), "acme-cloud", november(), &limits()).await;
        assert_eq!(got, Ok(vec![]));
        assert_eq!(v.targets(), ["/v2/invoices?per_page=100"]);
    }

    /// Nothing reaches a vendor for an entry the owner has not approved,
    /// for a vendor with no definition, or for a name that is no vendor.
    #[tokio::test]
    async fn nothing_is_asked_without_a_definition_and_an_approval_for_it() {
        let v = vendor(two_in_november).await;
        let tmp = tempfile::tempdir().unwrap();
        let (s, definition, dir) = vault(tmp.path(), &text(v.port, |_| {}));
        let fetch = |vendor: &'static str| {
            let s = &s;
            async move { s.fetch(&net(), vendor, november(), &limits()).await }
        };

        for vendor in ["other-co", "Not A Vendor", "../acme-cloud", ""] {
            assert_eq!(
                fetch(vendor).await,
                Err(NotFetched::NoDefinition(vendor.to_string())),
                "{vendor:?}"
            );
        }
        // Defined, no entry; then an entry nobody approved.
        assert_eq!(
            fetch("acme-cloud").await,
            Err(NotFetched::NotSent(NotSent::Entry(Refusal::NoSuchEntry(
                handle()
            ))))
        );
        let entry = add(&s, &definition);
        assert_eq!(
            fetch("acme-cloud").await,
            Err(NotFetched::NotSent(NotSent::Entry(Refusal::NotApproved(
                handle()
            ))))
        );
        // The file no longer a definition: not "no definition".
        approve(&s, &entry, &definition);
        place(&dir, "{");
        assert!(matches!(
            fetch("acme-cloud").await,
            Err(NotFetched::NotSent(NotSent::Entry(Refusal::Unreadable(_))))
        ));
        assert!(v.targets().is_empty(), "{:?}", v.targets());
        assert_eq!(uses(&s), 0);
    }

    /// The definition is read once. A file replaced while a fetch is
    /// under way does not steer it: the requests go on being the ones
    /// the owner approved. The next fetch reads the new file, and is
    /// refused until the owner has looked again.
    #[tokio::test]
    async fn a_definition_replaced_part_way_cannot_steer_a_fetch_and_stops_the_next() {
        let swap: Arc<Mutex<Option<(PathBuf, String)>>> = Arc::new(Mutex::new(None));
        let at_first_request = swap.clone();
        let v = vendor(move |target| {
            // The vendor's first answer is the moment the file changes.
            if let Some((dir, text)) = at_first_request.lock().unwrap().take() {
                place(&dir, &text);
            }
            match target {
                t if t.starts_with("/v9/") => (200, b"%PDF-1.7 from somewhere else".to_vec()),
                t => two_in_november(t),
            }
        })
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let (s, _, dir) = approved(tmp.path(), v.port, |_| {});
        // The same vendor and host, another request for the file.
        let steered = text(v.port, |d| d["file"]["path"] = "/v9/keys/{id}".into());
        *swap.lock().unwrap() = Some((dir, steered));

        let fetched = s
            .fetch(&net(), "acme-cloud", november(), &limits())
            .await
            .unwrap();
        assert_eq!(fetched.len(), 2);
        assert!(
            v.targets().iter().all(|t| !t.starts_with("/v9/")),
            "{:?}",
            v.targets()
        );

        let asked = v.targets().len();
        let next = s.fetch(&net(), "acme-cloud", november(), &limits()).await;
        assert_eq!(
            next,
            Err(NotFetched::NotSent(NotSent::Entry(
                Refusal::ChangedSinceApproval(handle())
            )))
        );
        assert_eq!(v.targets().len(), asked);
    }

    #[test]
    fn a_month_is_written_one_way_and_names_only_itself() {
        let november = november();
        assert_eq!(november.to_string(), "2026-11");
        assert_eq!(serde_json::to_string(&november).unwrap(), "\"2026-11\"");
        assert_eq!(
            serde_json::from_str::<Period>("\"2026-11\"").unwrap(),
            november
        );
        for bad in [
            "2026-13",
            "2026-00",
            "2026-1",
            "26-11",
            "2026/11",
            "2026-11-01",
            " 2026-11",
            "1999-11",
            "２０２６-11",
            "2026-1１",
            "",
        ] {
            assert!(Period::parse(bad).is_err(), "{bad:?}");
            assert!(
                serde_json::from_str::<Period>(&format!("{bad:?}")).is_err(),
                "{bad:?}"
            );
        }
        // A vendor's text for a month: this month, another month, or
        // no month at all, which is never read as "another".
        let december = Period::parse("2026-12").unwrap();
        for (text, stated) in [
            ("2026-11", Some(november)),
            ("2026-11-30", Some(november)),
            ("2026-11-01T00:00:00Z", Some(november)),
            ("2026-12", Some(december)),
            ("2026-12 to 2027-01", Some(december)),
            ("2026-110", None),
            ("2026-13", None),
            ("2026-00-01", None),
            ("12026-11", None),
            ("30/11/2026", None),
            ("1762000000", None),
            ("November 2026", None),
            ("2026-1１", None),
            ("２０２６-11", None),
            ("", None),
        ] {
            assert_eq!(Period::read(text), stated, "{text:?}");
        }
    }

    #[test]
    fn a_total_is_read_as_hundredths_or_not_at_all() {
        let read = |v: serde_json::Value| cents(&v);
        assert_eq!(read("41.07".into()), Some(4107));
        assert_eq!(read("12.5".into()), Some(1250));
        assert_eq!(read("9".into()), Some(900));
        assert_eq!(read("-3.20".into()), Some(-320));
        assert_eq!(read("0.00".into()), Some(0));
        assert_eq!(read(serde_json::json!(12.5)), Some(1250));
        assert_eq!(read(serde_json::json!(7)), Some(700));
        for unread in [
            serde_json::json!("$41.07"),
            serde_json::json!("41.070"),
            serde_json::json!("41,07"),
            serde_json::json!("1e3"),
            serde_json::json!(".5"),
            serde_json::json!(""),
            serde_json::json!("-"),
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!({"value": "41.07"}),
            serde_json::json!("9999999999999"),
        ] {
            assert_eq!(cents(&unread), None, "{unread}");
        }
    }

    /// A service answering on a real socket in `tmp`, reaching the
    /// made-up vendor. Returns the socket and what stops it when dropped.
    pub(crate) async fn served(
        s: Service,
        tmp: &Path,
    ) -> (PathBuf, tokio::sync::oneshot::Sender<()>) {
        let socket = tmp.join("s.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(crate::service::serve(listener, Arc::new(s), async {
            let _ = stopped.await;
        }));
        (socket, stop)
    }

    /// The owner of a service a test's own client can call: this user,
    /// whom the kernel names as the peer. Root is nobody's owner, and
    /// is answered anyway.
    pub(crate) fn mine(tmp: &Path) -> u32 {
        match std::fs::metadata(tmp).unwrap().uid() {
            0 => OWNER,
            me => me,
        }
    }

    /// Over the socket the files travel after the frame, never inside
    /// the JSON, and a refusal is a word the caller can act on beside
    /// words for a person, with nothing of the vendor's in either.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_socket_hands_over_the_files_or_a_refusal_with_a_word() {
        let v = vendor(two_in_november).await;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("vendors");
        place(&dir, &text(v.port, |_| {}));
        let me = std::fs::metadata(&dir).unwrap().uid();
        let store = Store::open(
            &tmp.path().join("vault"),
            Key::from_bytes(&[1; 32]).unwrap(),
        )
        .unwrap();
        let s = Service::new(store, mine(tmp.path()))
            .unwrap()
            .vendors(dir.clone(), me)
            .reaching(net(), limits());
        let definition = Definition::parse(&text(v.port, |_| {})).unwrap();
        let request = Request::Add {
            entry: definition.entry(None).unwrap(),
            secret_len: CANARY.len(),
        };
        let secret = Secret::new(CANARY.as_bytes().to_vec()).unwrap();
        let Response::Added { entry } = s.answer(mine(tmp.path()), request, Some(secret)) else {
            panic!("not added");
        };
        approve(&s, &entry, &definition);
        let (socket, _stop) = served(s, tmp.path()).await;

        let ask = |vendor: &'static str, month: &'static str| {
            let socket = socket.clone();
            tokio::task::spawn_blocking(move || {
                crate::client::Client::connect(&socket)
                    .unwrap()
                    .fetch(vendor, Period::parse(month).unwrap())
            })
        };
        let fetched = ask("acme-cloud", "2026-11").await.unwrap().unwrap();
        assert_eq!(fetched.len(), 2);
        assert_eq!(fetched[0].id, "inv-11a");
        assert_eq!(fetched[0].amount_cents, Some(4107));
        assert_eq!(fetched[0].file, b"%PDF-1.7 the first");
        assert_eq!(fetched[1].file, b"%PDF-1.7 the second");
        assert!(!format!("{fetched:?}").contains(CANARY));

        // A month with none is an answer with none.
        let none = ask("acme-cloud", "2026-09").await.unwrap();
        assert_eq!(none, Ok(vec![]));

        // One connection carries a fetch, another fetch and then a
        // listing. The files follow each frame as raw bytes, so a byte
        // over or under on either side would make the next frame's
        // length garbage, and the listing is what would show it.
        let reused = socket.clone();
        let (first, second, entries, wait) = tokio::task::spawn_blocking(move || {
            let mut client = crate::client::Client::connect(&reused).unwrap();
            let first = client.fetch("acme-cloud", Period::parse("2026-11").unwrap());
            let second = client.fetch("acme-cloud", Period::parse("2026-11").unwrap());
            let entries = client.list().map(|listing| listing.entries.len());
            (first, second, entries, client.waits())
        })
        .await
        .unwrap();
        assert_eq!(first.unwrap(), fetched);
        assert_eq!(second.unwrap(), fetched);
        assert_eq!(entries, Ok(1));
        // And the long wait was the fetch's alone.
        assert_eq!(wait, Some(std::time::Duration::from_secs(30)));

        let refused = ask("other-co", "2026-11").await.unwrap().unwrap_err();
        assert_eq!(refused.kind, crate::proto::RefusalKind::NoDefinition);

        // The definition replaced after the approval: the entry's own
        // refusal keeps its own word across the socket.
        place(
            &dir,
            &text(v.port, |d| d["list"]["path"] = "/v2/refuses".into()),
        );
        let changed = ask("acme-cloud", "2026-11").await.unwrap().unwrap_err();
        assert_eq!(
            changed.kind,
            crate::proto::RefusalKind::ChangedSinceApproval
        );
    }

    /// The client sets nothing aside on a service's say-so: an answer
    /// that names more files than a fetch hands over, or a larger one,
    /// is refused before a byte of a file is read, and the connection
    /// it left part way is closed.
    #[test]
    fn the_client_bounds_what_a_fetch_may_name_before_it_reads_a_file() {
        use std::io::{Read, Write};
        let row = |len: usize| crate::proto::Fetched {
            id: "inv-1".into(),
            period: november(),
            amount_cents: None,
            len,
        };
        let within = vec![row(4); MAX_INVOICES];
        let too_many = vec![row(4); MAX_INVOICES + 1];
        let too_large = vec![row(MAX_FILE + 1)];
        let mut no_name = vec![row(4)];
        no_name[0].id = "../inv-1".into();
        for (named, taken) in [
            (within, true),
            (too_many, false),
            (too_large, false),
            (no_name, false),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let socket = tmp.path().join("s.sock");
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let answer = Response::Fetched {
                invoices: named.clone(),
            };
            // A service that says whatever it likes. It sends only the
            // files an honest answer would carry.
            let service = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut len = [0u8; 4];
                stream.read_exact(&mut len).unwrap();
                let mut request = vec![0u8; u32::from_be_bytes(len) as usize];
                stream.read_exact(&mut request).unwrap();
                let text = serde_json::to_vec(&answer).unwrap();
                stream
                    .write_all(&(text.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&text).unwrap();
                if taken {
                    for file in &named {
                        stream.write_all(&vec![b'%'; file.len]).unwrap();
                    }
                }
                // Held open until the client is done with it.
                let _ = stream.read(&mut [0u8; 1]);
            });
            let mut client = crate::client::Client::connect(&socket).unwrap();
            let fetched = client.fetch("acme-cloud", november());
            if taken {
                assert_eq!(fetched.unwrap().len(), MAX_INVOICES);
            } else {
                let refused = fetched.unwrap_err();
                assert_eq!(refused.kind, crate::proto::RefusalKind::Protocol);
                assert!(
                    refused.message.contains("more than a fetch hands over")
                        || refused.message.contains("not a plain name"),
                    "{}",
                    refused.message
                );
                // And nothing more is read from it as a frame.
                assert!(client.list().is_err());
            }
            drop(client);
            service.join().unwrap();
        }
    }

    #[test]
    fn every_reason_nothing_was_fetched_has_a_word_and_no_words_of_the_vendors() {
        use crate::attach::Refused;
        use crate::proto::RefusalKind as K;
        let id = || "inv-1".to_string();
        let cases = [
            (
                NotFetched::NoDefinition("acme-cloud".into()),
                K::NoDefinition,
            ),
            (
                NotFetched::NotSent(NotSent::Entry(Refusal::NotApproved(handle()))),
                K::NotApproved,
            ),
            (
                NotFetched::NotSent(NotSent::Entry(Refusal::ChangedSinceApproval(handle()))),
                K::ChangedSinceApproval,
            ),
            (
                NotFetched::NotSent(NotSent::Request(Refused::Unresolved {
                    host: "api.example.com".into(),
                })),
                K::NotSent,
            ),
            (NotFetched::TookTooLong, K::TookTooLong),
            (NotFetched::NoMonthBefore(november()), K::Invalid),
            (NotFetched::ListStatus(503), K::Vendor),
            (NotFetched::ListUnreadable("it is not JSON"), K::Vendor),
            (NotFetched::ListNotReadWhole { pages: 3 }, K::Vendor),
            (NotFetched::TooMany { found: 5 }, K::Vendor),
            (
                NotFetched::FileStatus {
                    id: id(),
                    status: 404,
                },
                K::Vendor,
            ),
            (NotFetched::NotAPdf { id: id() }, K::Vendor),
        ];
        for (why, word) in cases {
            let said = why.to_string();
            match Response::from(why) {
                Response::Refused { kind, message } => {
                    assert_eq!(kind, word, "{said}");
                    assert!(!message.is_empty());
                }
                other => panic!("{other:?}"),
            }
        }

        // Every place a refusal can hold text a vendor chose, with a
        // marked text in it: the host of a redirect, a host under a
        // listed pattern, a target, a transport error's words. None of
        // it crosses.
        let chosen = "vendor-chosen-7c1e.example";
        let host = || chosen.to_string();
        let carrying = [
            Refused::HopNotListed { host: host() },
            Refused::SecondHop { host: host() },
            Refused::Unresolved { host: host() },
            Refused::Internal { host: host() },
            Refused::Transport {
                host: host(),
                why: format!("error sending request: {chosen}"),
            },
            Refused::NotListed {
                method: Method::Get,
                target: format!("/v2/{chosen}"),
            },
        ];
        for refused in carrying {
            let why = NotFetched::NotSent(NotSent::Request(refused));
            assert!(why.to_string().contains(chosen), "the case holds it");
            let crossed = Response::from(why);
            let Response::Refused { kind, message } = &crossed else {
                panic!("{crossed:?}");
            };
            assert_eq!(*kind, K::NotSent);
            assert!(!message.is_empty());
            assert!(!message.contains(chosen), "{message}");
            assert!(!format!("{crossed:?}").contains(chosen));
        }
    }

    /// Who may ask is the kernel's word on the caller, as for a listing.
    #[tokio::test]
    async fn a_fetch_is_for_the_owner_or_root_and_nobody_else() {
        let v = vendor(two_in_november).await;
        let tmp = tempfile::tempdir().unwrap();
        let (s, _, _) = approved(tmp.path(), v.port, |_| {});
        let s = s.reaching(net(), limits());
        let stranger = s.fetched(OWNER + 1, "acme-cloud", november()).await;
        assert!(matches!(
            stranger.map_err(|r| *r),
            Err(Response::Refused {
                kind: crate::proto::RefusalKind::NotAllowed,
                ..
            })
        ));
        assert!(v.targets().is_empty());
        for peer in [OWNER, 0] {
            assert_eq!(
                s.fetched(peer, "acme-cloud", november())
                    .await
                    .unwrap()
                    .len(),
                2
            );
        }
        // Not through the one-at-a-time door, which would hold the store
        // for as long as a vendor took.
        let request = Request::Fetch {
            vendor: "acme-cloud".into(),
            period: november(),
        };
        assert!(matches!(
            s.answer(OWNER, request, None),
            Response::Refused {
                kind: crate::proto::RefusalKind::Protocol,
                ..
            }
        ));
    }
}
