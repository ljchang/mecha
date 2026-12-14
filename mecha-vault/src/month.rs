//! A month's invoices: which vendors the month needs, and what was
//! fetched for them, kept until the caller says it was saved.
//!
//! The caller names a month and nothing else. Which vendors that means
//! is the month's need list, which the owner's side sets from the
//! owner's statement ([`crate::proto::Request::Need`]); no call for a
//! month can name a vendor. A month with no list is refused by name,
//! never read as a month that needs nothing.
//!
//! **One fetch for a vendor and a month, however many calls ask.** A
//! call starts a fetch for each needed vendor that has nothing kept and
//! none running, waits [`WAIT`] for them and answers with a row for
//! each. A fetch a call stopped waiting for goes on, and the next call
//! joins it. Two months of one vendor take turns.
//!
//! **"Fetched" is fetched from the vendor, never delivered.** What was
//! fetched is written under the vault's directory and handed over on
//! every call for the month until the caller says which files it saved
//! ([`crate::proto::Request::Saved`]). A file said to be saved is not
//! handed over again, and the vault's copy of it goes. The files in one
//! answer are bounded together ([`MAX_HANDED`]); one that would pass the
//! bound is counted in its row and comes with a later call.
//!
//! **A vendor that failed is its own row.** An answer is rows, and a
//! row that is broken does not make the answer a refusal: the other
//! vendors' files still arrive.

use crate::entry::{Digest, Handle, Kind};
use crate::fetch::{Invoice, NotFetched, Period, Which, MAX_FILE, MAX_INVOICES};
use crate::proto::{Fetched, RefusalKind, Request, Response};
use crate::service::Service;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

/// The most vendors one month's list names.
pub const MAX_NEEDED: usize = 32;

/// The most file bytes one answer carries, every vendor together. Under
/// what mecha saves from one tool result (25 MB), which checks each file
/// alone and keeps no sum.
pub const MAX_HANDED: usize = 24 << 20;

/// How long a call waits for the fetches it started or joined. Well
/// under the two minutes mecha gives a server to answer a request.
pub const WAIT: Duration = Duration::from_secs(90);

/// One vendor's row in the answer for a month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VendorRow {
    pub vendor: String,
    #[serde(flatten)]
    pub state: VendorState,
    /// The files that follow the frame for this vendor, in this order.
    pub files: Vec<Fetched>,
    /// Fetched and kept, and not in this answer because the answer was
    /// full. They come with a later call.
    pub later: usize,
    /// Fetched, and already said to be saved. Not handed over again.
    pub saved: usize,
}

/// Where one vendor stands for a month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VendorState {
    /// Its invoices for the month were fetched from the vendor.
    Fetched,
    /// Its whole list was read and holds no invoice for the month. Not
    /// kept: the next call asks again.
    NoInvoice,
    /// A fetch is still running. The same call again joins it.
    InProgress,
    /// Nothing was fetched, and why. The next call tries again.
    Broken { kind: RefusalKind, message: String },
    /// A state a later build added.
    #[serde(other)]
    Unknown,
}

/// One file the caller wrote: the vendor and the invoice's id, as the
/// row that handed it over named them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedFile {
    pub vendor: String,
    pub id: String,
}

/// How a fetch for a vendor and a month ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Kept,
    NoInvoice,
    Broken(RefusalKind, String),
}

impl From<NotFetched> for Outcome {
    fn from(why: NotFetched) -> Outcome {
        match Response::from(why) {
            Response::Refused { kind, message } => Outcome::Broken(kind, message),
            other => Outcome::Broken(RefusalKind::Unknown, format!("{other:?}")),
        }
    }
}

// The three files below are read by whatever build runs next, an older
// one included. None refuses a field it does not know: a file a later
// build wrote would otherwise be a month nothing can fetch for again.
#[derive(Serialize, Deserialize)]
struct Need {
    vendors: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    invoices: Vec<KeptInvoice>,
}

/// One invoice as kept. Its file is beside this list under its place in
/// it, `0.pdf` for the first, so no name on disk is a vendor's text.
#[derive(Serialize, Deserialize)]
struct KeptInvoice {
    id: String,
    period: Period,
    amount_cents: Option<i64>,
    len: usize,
    sha256: Digest,
    saved: bool,
}

/// What one vendor's row hands over.
struct Handed {
    files: Vec<(Fetched, Vec<u8>)>,
    later: usize,
    saved: usize,
}

/// A vendor's name as a need list may hold it: what a handle's vendor
/// may be. It becomes a directory's name, so it is checked wherever it
/// arrives, the vault's own file included.
fn a_vendor(name: &str) -> bool {
    Handle::new(name, Kind::ApiToken).is_ok()
}

fn failed(what: &str, path: &Path, e: io::Error) -> String {
    format!("cannot {what} {}: {e}", path.display())
}

/// The months on disk: `months/<YYYY-MM>/need.json`, and for each vendor
/// fetched `months/<YYYY-MM>/<vendor>/kept.json` with its files.
struct Disk {
    dir: PathBuf,
    /// Held while what is kept is changed or handed over, so a file is
    /// never read while it is being let go.
    changing: Mutex<()>,
}

impl Disk {
    fn month(&self, month: Period) -> PathBuf {
        self.dir.join(month.to_string())
    }

    fn vendor(&self, month: Period, vendor: &str) -> PathBuf {
        self.month(month).join(vendor)
    }

    fn make(dir: &Path) -> Result<(), String> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| failed("make", dir, e))
    }

    /// Written beside and moved in, the vault's alone. A reader sees the
    /// old file or the new one.
    fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
        let mut beside = path.as_os_str().to_owned();
        beside.push(".new");
        let beside = PathBuf::from(beside);
        let written = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&beside)
            .and_then(|mut file| {
                file.write_all(bytes)?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&beside, path))
            // The rename is in the directory, and is made to last there.
            .and_then(|()| match path.parent() {
                Some(dir) => fs::File::open(dir)?.sync_all(),
                None => Ok(()),
            });
        written.map_err(|e| failed("write", path, e))
    }

    /// A file of the vault's own, or `None` where there is none. One
    /// that is there and does not read is an error, never `None`.
    fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
        let text = match fs::read(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(failed("read", path, e)),
        };
        serde_json::from_slice(&text)
            .map(Some)
            .map_err(|e| format!("{} is not what the vault wrote: {e}", path.display()))
    }

    fn need(&self, month: Period) -> Result<Option<Vec<String>>, String> {
        let path = self.month(month).join("need.json");
        let Some(need) = Self::read::<Need>(&path)? else {
            return Ok(None);
        };
        if need.vendors.len() > MAX_NEEDED || !need.vendors.iter().all(|v| a_vendor(v)) {
            return Err(format!("{} is not what the vault wrote", path.display()));
        }
        Ok(Some(need.vendors))
    }

    fn set_need(&self, month: Period, vendors: &[String]) -> Result<(), String> {
        let _held = self.changing.lock().unwrap_or_else(|e| e.into_inner());
        Self::make(&self.month(month))?;
        let need = Need {
            vendors: vendors.to_vec(),
        };
        let text = serde_json::to_vec(&need).map_err(|e| e.to_string())?;
        Self::write(&self.month(month).join("need.json"), &text)
    }

    /// Whether anything is kept for the vendor and the month. A list
    /// that is there and unreadable is kept: its row says so, and no
    /// fetch is started over it.
    fn is_kept(&self, month: Period, vendor: &str) -> bool {
        self.vendor(month, vendor)
            .join("kept.json")
            .symlink_metadata()
            .is_ok()
    }

    /// Keeps a fetch's invoices. The files go first and the list last,
    /// so a list that is there names only files that are whole.
    fn keep(&self, month: Period, vendor: &str, invoices: &[Invoice]) -> Result<(), String> {
        let _held = self.changing.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.vendor(month, vendor);
        Self::make(&dir)?;
        let mut kept = Vec::with_capacity(invoices.len());
        for (n, invoice) in invoices.iter().enumerate() {
            Self::write(&dir.join(format!("{n}.pdf")), &invoice.file)?;
            kept.push(KeptInvoice {
                id: invoice.id.clone(),
                period: invoice.period,
                amount_cents: invoice.amount_cents,
                len: invoice.file.len(),
                sha256: Digest::of(&invoice.file),
                saved: false,
            });
        }
        let text = serde_json::to_vec(&Kept { invoices: kept }).map_err(|e| e.to_string())?;
        Self::write(&dir.join("kept.json"), &text)
    }

    fn kept(&self, month: Period, vendor: &str) -> Result<Kept, String> {
        let path = self.vendor(month, vendor).join("kept.json");
        let kept: Kept =
            Self::read(&path)?.ok_or_else(|| format!("{} is not there", path.display()))?;
        if kept.invoices.len() > MAX_INVOICES || kept.invoices.iter().any(|i| i.len > MAX_FILE) {
            return Err(format!("{} is not what the vault wrote", path.display()));
        }
        Ok(kept)
    }

    /// The vendor's files not yet said to be saved, as many as fit in
    /// `room`, each checked against what was kept. The caller holds
    /// `changing`.
    fn hand(&self, month: Period, vendor: &str, room: &mut usize) -> Result<Handed, String> {
        let kept = self.kept(month, vendor)?;
        let dir = self.vendor(month, vendor);
        // Taken from `room` only when every file of the vendor's read.
        let mut left = *room;
        let mut handed = Handed {
            files: Vec::new(),
            later: 0,
            saved: 0,
        };
        for (n, invoice) in kept.invoices.into_iter().enumerate() {
            if invoice.saved {
                handed.saved += 1;
                continue;
            }
            if invoice.len > left {
                handed.later += 1;
                continue;
            }
            let path = dir.join(format!("{n}.pdf"));
            let file = fs::read(&path).map_err(|e| failed("read", &path, e))?;
            // A kept file that changed is not handed over as the
            // vendor's.
            if file.len() != invoice.len || Digest::of(&file) != invoice.sha256 {
                return Err(format!("{} is not the file that was kept", path.display()));
            }
            left -= invoice.len;
            let row = Fetched {
                id: invoice.id,
                period: invoice.period,
                amount_cents: invoice.amount_cents,
                len: invoice.len,
            };
            handed.files.push((row, file));
        }
        *room = left;
        Ok(handed)
    }

    /// Marks files saved and lets the vault's copies go. Every file is
    /// one that is kept, or nothing is marked.
    fn saved(&self, month: Period, files: &[SavedFile]) -> Result<(), (RefusalKind, String)> {
        let _held = self.changing.lock().unwrap_or_else(|e| e.into_inner());
        let mut by_vendor: Vec<(&str, Kept, Vec<usize>)> = Vec::new();
        for file in files {
            let nothing = || {
                (
                    RefusalKind::Invalid,
                    "a file named as saved is not one the vault kept".to_string(),
                )
            };
            let store = |e: String| (RefusalKind::Store, e);
            if !a_vendor(&file.vendor) {
                return Err(nothing());
            }
            let at = match by_vendor.iter().position(|(v, _, _)| *v == file.vendor) {
                Some(at) => at,
                None => {
                    if !self.is_kept(month, &file.vendor) {
                        return Err(nothing());
                    }
                    let kept = self.kept(month, &file.vendor).map_err(store)?;
                    by_vendor.push((&file.vendor, kept, Vec::new()));
                    by_vendor.len() - 1
                }
            };
            let (_, kept, marked) = &mut by_vendor[at];
            let n = kept
                .invoices
                .iter()
                .position(|invoice| invoice.id == file.id)
                .ok_or_else(nothing)?;
            marked.push(n);
        }
        for (vendor, mut kept, marked) in by_vendor {
            let dir = self.vendor(month, vendor);
            for n in &marked {
                kept.invoices[*n].saved = true;
            }
            // The list first: stopped between the two, a file is left
            // that nothing hands over, and none is handed over twice.
            let store = |e: String| (RefusalKind::Store, e);
            let text = serde_json::to_vec(&kept).map_err(|e| store(e.to_string()))?;
            Self::write(&dir.join("kept.json"), &text).map_err(store)?;
            for n in marked {
                let path = dir.join(format!("{n}.pdf"));
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(store(failed("remove", &path, e))),
                }
            }
        }
        Ok(())
    }
}

type Job = watch::Receiver<Option<Outcome>>;

/// What the service holds for months: the files on disk, and the
/// fetches that are running.
pub(crate) struct Months {
    disk: Arc<Disk>,
    /// One for each vendor and month with a fetch running, or finished
    /// and not yet collected by a call.
    jobs: Mutex<HashMap<(String, Period), Job>>,
    /// One vendor is asked by one fetch at a time.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    pub(crate) wait: Duration,
    pub(crate) handed: usize,
}

impl Months {
    /// Under the vault's own directory, which is the vault's alone.
    pub(crate) fn under(vault: &Path) -> Months {
        Months {
            disk: Arc::new(Disk {
                dir: vault.join("months"),
                changing: Mutex::new(()),
            }),
            jobs: Mutex::new(HashMap::new()),
            turns: Mutex::new(HashMap::new()),
            wait: WAIT,
            handed: MAX_HANDED,
        }
    }

    fn turn(&self, vendor: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut turns = self.turns.lock().unwrap_or_else(|e| e.into_inner());
        turns.entry(vendor.to_string()).or_default().clone()
    }

    /// Sets a month's need list: the vendors, each a name a handle
    /// could have, once each.
    pub(crate) fn need(&self, month: Period, vendors: Vec<String>) -> Response {
        let mut vendors = vendors;
        vendors.sort();
        vendors.dedup();
        if vendors.len() > MAX_NEEDED {
            return Response::refused(
                RefusalKind::Invalid,
                format!("a month's list names at most {MAX_NEEDED} vendors"),
            );
        }
        if !vendors.iter().all(|vendor| a_vendor(vendor)) {
            return Response::refused(
                RefusalKind::Invalid,
                "a name in the list is not one a vendor can have",
            );
        }
        match self.disk.set_need(month, &vendors) {
            Ok(()) => Response::Needed { vendors },
            Err(e) => Response::refused(RefusalKind::Store, e),
        }
    }

    pub(crate) fn saved(&self, month: Period, files: &[SavedFile]) -> Response {
        if files.len() > MAX_NEEDED * MAX_INVOICES {
            return Response::refused(RefusalKind::Invalid, "more files than a month has");
        }
        match self.disk.saved(month, files) {
            Ok(()) => Response::Noted,
            Err((kind, e)) => Response::refused(kind, e),
        }
    }
}

/// One fetch for a vendor and a month, to its end whoever is waiting.
async fn fetch(
    service: Arc<Service>,
    vendor: String,
    month: Period,
    done: watch::Sender<Option<Outcome>>,
) {
    let turn = service.months.turn(&vendor);
    let _held = turn.lock().await;
    let outcome = match service.fetch_bounded(&vendor, Which::Charged(month)).await {
        Err(why) => why.into(),
        Ok(invoices) if invoices.is_empty() => Outcome::NoInvoice,
        Ok(invoices) => {
            let disk = service.months.disk.clone();
            let name = vendor.clone();
            let kept =
                tokio::task::spawn_blocking(move || disk.keep(month, &name, &invoices)).await;
            match kept {
                Ok(Ok(())) => Outcome::Kept,
                Ok(Err(e)) => Outcome::Broken(RefusalKind::Store, e),
                Err(_) => Outcome::Broken(
                    RefusalKind::Store,
                    "what was fetched could not be kept".into(),
                ),
            }
        }
    };
    done.send_replace(Some(outcome));
}

/// A month's answer: a row for each vendor, each with its files.
pub type Rows = Vec<(VendorRow, Vec<Vec<u8>>)>;

impl Service {
    /// Answers a call for a month from the user `peer`: a row for each
    /// vendor the month's list names, with the files that are kept and
    /// not yet said to be saved.
    pub async fn month(self: &Arc<Self>, peer: u32, month: Period) -> Result<Rows, Box<Response>> {
        let refused = |kind, message: String| Box::new(Response::refused(kind, message));
        if !self.may(peer, &Request::Month { period: month }) {
            return Err(refused(
                RefusalKind::NotAllowed,
                "the vault answers its owner, and this is another user".into(),
            ));
        }
        let needed = match self.months.disk.need(month) {
            Ok(Some(needed)) => needed,
            // No list is not a list of nobody.
            Ok(None) => {
                return Err(refused(
                    RefusalKind::NoNeedList,
                    format!(
                        "no list of vendors for {month}: the owner marks the month's statement \
                         first, and the list is read from it"
                    ),
                ))
            }
            Err(e) => return Err(refused(RefusalKind::Store, e)),
        };

        // A fetch for each vendor with nothing kept and none running.
        let mut asked: Vec<(String, Option<Job>)> = Vec::with_capacity(needed.len());
        {
            let mut jobs = self.months.jobs.lock().unwrap_or_else(|e| e.into_inner());
            for vendor in needed {
                let key = (vendor.clone(), month);
                let job = match jobs.get(&key) {
                    Some(running) => Some(running.clone()),
                    None if self.months.disk.is_kept(month, &vendor) => None,
                    None => {
                        let (done, job) = watch::channel(None);
                        jobs.insert(key, job.clone());
                        tokio::spawn(fetch(self.clone(), vendor.clone(), month, done));
                        Some(job)
                    }
                };
                asked.push((vendor, job));
            }
        }

        // One wait for all of them, and a fetch still going at the end
        // of it goes on.
        let until = tokio::time::Instant::now() + self.months.wait;
        let mut ended: Vec<(String, Option<Outcome>)> = Vec::with_capacity(asked.len());
        for (vendor, job) in asked {
            let Some(mut job) = job else {
                ended.push((vendor, Some(Outcome::Kept)));
                continue;
            };
            let outcome = match tokio::time::timeout_at(until, job.wait_for(Option::is_some)).await
            {
                Ok(Ok(done)) => done.clone(),
                Ok(Err(_)) => Some(Outcome::Broken(
                    RefusalKind::Store,
                    "the fetch stopped before it finished".into(),
                )),
                Err(_) => None,
            };
            if outcome.is_some() {
                // Collected, so the call after this one starts again
                // where nothing was kept. Only this fetch's own entry
                // goes: another call may already have started the next.
                let mut jobs = self.months.jobs.lock().unwrap_or_else(|e| e.into_inner());
                let key = (vendor.clone(), month);
                if jobs.get(&key).is_some_and(|held| held.same_channel(&job)) {
                    jobs.remove(&key);
                }
            }
            ended.push((vendor, outcome));
        }

        let disk = self.months.disk.clone();
        let mut room = self.months.handed;
        let rows = tokio::task::spawn_blocking(move || {
            let _held = disk.changing.lock().unwrap_or_else(|e| e.into_inner());
            let mut rows: Rows = Vec::with_capacity(ended.len());
            for (vendor, outcome) in ended {
                let mut row = VendorRow {
                    vendor,
                    state: VendorState::InProgress,
                    files: Vec::new(),
                    later: 0,
                    saved: 0,
                };
                let mut files = Vec::new();
                row.state = match outcome {
                    None => VendorState::InProgress,
                    Some(Outcome::NoInvoice) => VendorState::NoInvoice,
                    Some(Outcome::Broken(kind, message)) => VendorState::Broken { kind, message },
                    Some(Outcome::Kept) => match disk.hand(month, &row.vendor, &mut room) {
                        Ok(handed) => {
                            row.later = handed.later;
                            row.saved = handed.saved;
                            for (file, bytes) in handed.files {
                                row.files.push(file);
                                files.push(bytes);
                            }
                            VendorState::Fetched
                        }
                        Err(message) => VendorState::Broken {
                            kind: RefusalKind::Store,
                            message,
                        },
                    },
                };
                rows.push((row, files));
            }
            rows
        })
        .await;
        rows.map_err(|_| {
            refused(
                RefusalKind::Store,
                "what is kept for the month could not be read".into(),
            )
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::client::Client;
    use crate::fetch::tests::{json, mine, ready, served, slow_vendor, vendor, OWNER};
    use std::os::unix::fs::PermissionsExt;

    fn december() -> Period {
        Period::parse("2026-12").unwrap()
    }

    /// The made-up vendor's list: one invoice for December and two for
    /// November. Its definition says a card is charged the month after.
    pub(crate) fn listed(target: &str) -> (u16, Vec<u8>) {
        match target {
            "/v2/invoices?per_page=100&page=1" => json(serde_json::json!({"invoices": [
                {"invoice_uuid": "inv-12", "invoice_period": "2026-12", "amount": "3.00"},
                {"invoice_uuid": "inv-11", "invoice_period": "2026-11", "amount": "41.07"},
                {"invoice_uuid": "inv-11b", "invoice_period": "2026-11", "amount": "2.00"},
            ]})),
            "/v2/invoices?per_page=100&page=2" => json(serde_json::json!({"invoices": []})),
            "/v2/invoices/inv-11/pdf" => (200, b"%PDF-1.7 november".to_vec()),
            "/v2/invoices/inv-11b/pdf" => (200, b"%PDF-1.7 november, the second".to_vec()),
            "/v2/invoices/inv-12/pdf" => (200, b"%PDF-1.7 december".to_vec()),
            _ => (404, b"no".to_vec()),
        }
    }

    fn need(s: &Service, month: Period, vendors: &[&str]) -> Response {
        let request = Request::Need {
            period: month,
            vendors: vendors.iter().map(|v| v.to_string()).collect(),
        };
        s.answer(OWNER, request, None)
    }

    fn saved(s: &Service, month: Period, files: &[(&str, &str)]) -> Response {
        let request = Request::Saved {
            period: month,
            files: files
                .iter()
                .map(|(vendor, id)| SavedFile {
                    vendor: vendor.to_string(),
                    id: id.to_string(),
                })
                .collect(),
        };
        s.answer(OWNER, request, None)
    }

    fn ids(row: &VendorRow) -> Vec<&str> {
        row.files.iter().map(|file| file.id.as_str()).collect()
    }

    fn kind(response: &Response) -> Option<RefusalKind> {
        match response {
            Response::Refused { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    /// The whole of it: no list is a refusal, a charge in December is
    /// November's invoices, what was fetched is asked for once and
    /// handed over until it is said to be saved, and a vault started
    /// again still holds it.
    #[tokio::test]
    async fn a_month_is_fetched_once_and_handed_over_until_it_is_saved() {
        let v = vendor(listed).await;
        let tmp = tempfile::tempdir().unwrap();
        let s = Arc::new(ready(tmp.path(), v.port, OWNER));

        // A month with no list is not a month that needs nothing.
        let refused = s.month(OWNER, december()).await.unwrap_err();
        assert_eq!(kind(&refused), Some(RefusalKind::NoNeedList));
        assert!(v.targets().is_empty());

        assert_eq!(
            need(&s, december(), &["acme-cloud"]),
            Response::Needed {
                vendors: vec!["acme-cloud".into()]
            }
        );
        let rows = s.month(OWNER, december()).await.unwrap();
        assert_eq!(rows.len(), 1);
        let (row, files) = &rows[0];
        assert_eq!(row.vendor, "acme-cloud");
        assert_eq!(row.state, VendorState::Fetched);
        assert_eq!(ids(row), ["inv-11", "inv-11b"]);
        assert_eq!(row.files[0].amount_cents, Some(4107));
        assert_eq!(row.files[0].period, Period::parse("2026-11").unwrap());
        assert_eq!((row.later, row.saved), (0, 0));
        assert_eq!(files[0], b"%PDF-1.7 november");
        assert_eq!(files[1], b"%PDF-1.7 november, the second");
        assert_eq!(row.files[1].len, files[1].len());

        // Asked again, the same files come and the vendor is not asked.
        let asked = v.targets().len();
        assert_eq!(s.month(OWNER, december()).await.unwrap(), rows);
        assert_eq!(v.targets().len(), asked);

        // What is kept is the vault's alone.
        let kept = tmp.path().join("vault/months/2026-12/acme-cloud");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&kept), 0o700);
        assert_eq!(mode(&kept.join("0.pdf")), 0o600);
        assert_eq!(mode(&kept.join("kept.json")), 0o600);

        // A vault started again over the same directory still holds
        // them, and still does not ask.
        drop(s);
        let s = Arc::new(ready(tmp.path(), v.port, OWNER));
        assert_eq!(s.month(OWNER, december()).await.unwrap(), rows);
        assert_eq!(v.targets().len(), asked);

        // A file said to be saved is not handed over again, and the
        // vault's copy of it goes.
        assert_eq!(
            saved(&s, december(), &[("acme-cloud", "inv-11")]),
            Response::Noted
        );
        let after = s.month(OWNER, december()).await.unwrap();
        assert_eq!(ids(&after[0].0), ["inv-11b"]);
        assert_eq!((after[0].0.later, after[0].0.saved), (0, 1));
        assert_eq!(after[0].1, [b"%PDF-1.7 november, the second".to_vec()]);
        assert!(!kept.join("0.pdf").exists());
        assert!(kept.join("1.pdf").exists());

        // A file the vault never kept is not one to mark, and nothing
        // named beside it is marked.
        for files in [
            vec![("acme-cloud", "inv-11b"), ("acme-cloud", "inv-99")],
            vec![("acme-cloud", "inv-11b"), ("other-co", "inv-1")],
            vec![("../acme-cloud", "inv-11b")],
        ] {
            let refused = saved(&s, december(), &files);
            assert_eq!(kind(&refused), Some(RefusalKind::Invalid), "{files:?}");
        }
        let still = s.month(OWNER, december()).await.unwrap();
        assert_eq!(ids(&still[0].0), ["inv-11b"]);

        // With every file saved the row says so, and nothing is asked.
        assert_eq!(
            saved(&s, december(), &[("acme-cloud", "inv-11b")]),
            Response::Noted
        );
        let done = s.month(OWNER, december()).await.unwrap();
        assert_eq!(done[0].0.state, VendorState::Fetched);
        assert!(done[0].0.files.is_empty());
        assert_eq!(done[0].0.saved, 2);
        assert_eq!(v.targets().len(), asked);
    }

    /// A vendor that could not be fetched is a row of its own beside
    /// the ones that were, and the answer is not a refusal.
    #[tokio::test]
    async fn a_vendor_that_failed_is_its_own_row_and_the_others_arrive() {
        let v = vendor(listed).await;
        let tmp = tempfile::tempdir().unwrap();
        let s = Arc::new(ready(tmp.path(), v.port, OWNER));
        // Stored once each and in order, whatever was sent.
        assert_eq!(
            need(&s, december(), &["other-co", "acme-cloud", "other-co"]),
            Response::Needed {
                vendors: vec!["acme-cloud".into(), "other-co".into()]
            }
        );
        let rows = s.month(OWNER, december()).await.unwrap();
        assert_eq!(rows[0].0.state, VendorState::Fetched);
        assert_eq!(rows[0].1.len(), 2);
        assert_eq!(rows[1].0.vendor, "other-co");
        assert!(matches!(
            rows[1].0.state,
            VendorState::Broken {
                kind: RefusalKind::NoDefinition,
                ..
            }
        ));
        assert!(rows[1].1.is_empty());
    }

    /// A list read whole with no invoice for the month is said as
    /// that, is not kept, and is asked again by the next call.
    #[tokio::test]
    async fn a_month_with_no_invoice_is_said_and_asked_again() {
        let v = vendor(listed).await;
        let tmp = tempfile::tempdir().unwrap();
        let s = Arc::new(ready(tmp.path(), v.port, OWNER));
        // A charge in October pays for September, and there is none.
        let october = Period::parse("2026-10").unwrap();
        need(&s, october, &["acme-cloud"]);
        let rows = s.month(OWNER, october).await.unwrap();
        assert_eq!(rows[0].0.state, VendorState::NoInvoice);
        assert!(rows[0].1.is_empty());
        assert!(!tmp.path().join("vault/months/2026-10/acme-cloud").exists());
        let asked = v.targets().len();
        s.month(OWNER, october).await.unwrap();
        assert!(v.targets().len() > asked, "asked again");
    }

    /// The files in one answer are bounded together. One that would
    /// pass the bound is counted in its row and comes once there is
    /// room, so every file arrives.
    #[tokio::test]
    async fn the_files_in_one_answer_are_bounded_together() {
        let v = vendor(listed).await;
        let tmp = tempfile::tempdir().unwrap();
        // Room for the first file (17 bytes) or the second (29), and
        // not for both.
        let s = Arc::new(ready(tmp.path(), v.port, OWNER).months(WAIT, 30));
        need(&s, december(), &["acme-cloud"]);
        let rows = s.month(OWNER, december()).await.unwrap();
        assert_eq!(ids(&rows[0].0), ["inv-11"]);
        assert_eq!(rows[0].0.later, 1);
        assert_eq!(rows[0].0.state, VendorState::Fetched);
        saved(&s, december(), &[("acme-cloud", "inv-11")]);
        let rows = s.month(OWNER, december()).await.unwrap();
        assert_eq!(ids(&rows[0].0), ["inv-11b"]);
        assert_eq!((rows[0].0.later, rows[0].0.saved), (0, 1));
    }

    /// A call that stops waiting does not stop the fetch, and the next
    /// call joins it: the vendor is asked once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_that_stops_waiting_leaves_the_fetch_running_and_the_next_joins_it() {
        // Counted as each list arrives, before the vendor is slow about
        // it, so a second fetch shows the moment it starts. The vendor
        // waits without holding a thread, so the fetch cannot end before
        // the first call stops waiting, on any machine.
        let lists = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let arrived = lists.clone();
        let slow = move |target: &str| {
            if target.ends_with("page=1") {
                arrived.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Duration::from_millis(400);
            }
            Duration::ZERO
        };
        let v = slow_vendor(slow, listed).await;
        let tmp = tempfile::tempdir().unwrap();
        let s = Arc::new(
            ready(tmp.path(), v.port, OWNER).months(Duration::from_millis(40), MAX_HANDED),
        );
        need(&s, december(), &["acme-cloud"]);
        let first = s.month(OWNER, december()).await.unwrap();
        assert_eq!(first[0].0.state, VendorState::InProgress);
        assert!(first[0].1.is_empty());

        let mut calls = 0;
        let rows = loop {
            let rows = s.month(OWNER, december()).await.unwrap();
            if rows[0].0.state != VendorState::InProgress {
                break rows;
            }
            calls += 1;
            assert!(calls < 200, "the fetch never ended");
        };
        assert!(calls > 0, "a later call joined the fetch while it ran");
        assert_eq!(rows[0].0.state, VendorState::Fetched);
        assert_eq!(rows[0].1.len(), 2);
        // A fetch a later call had started beside the first would have
        // taken its turn by now.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            lists.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one fetch, however many calls"
        );
    }

    /// A kept file that is no longer the file that was kept is not
    /// handed over as the vendor's, and no fetch is started over it.
    #[tokio::test]
    async fn what_is_kept_and_cannot_be_trusted_is_a_broken_row() {
        let v = vendor(listed).await;
        let tmp = tempfile::tempdir().unwrap();
        let s = Arc::new(ready(tmp.path(), v.port, OWNER));
        need(&s, december(), &["acme-cloud"]);
        s.month(OWNER, december()).await.unwrap();
        let asked = v.targets().len();
        let kept = tmp.path().join("vault/months/2026-12/acme-cloud");

        let whole = fs::read(kept.join("1.pdf")).unwrap();
        fs::write(kept.join("1.pdf"), b"%PDF-1.7 november, the sec0nd").unwrap();
        let rows = s.month(OWNER, december()).await.unwrap();
        assert!(matches!(
            rows[0].0.state,
            VendorState::Broken {
                kind: RefusalKind::Store,
                ..
            }
        ));
        assert!(rows[0].1.is_empty() && rows[0].0.files.is_empty());
        fs::write(kept.join("1.pdf"), whole).unwrap();
        assert_eq!(s.month(OWNER, december()).await.unwrap()[0].1.len(), 2);

        // A field a later build added is read past, not refused.
        let list = fs::read_to_string(kept.join("kept.json")).unwrap();
        let later = list.replacen('{', "{\"written_by\":\"a later build\",", 1);
        fs::write(kept.join("kept.json"), later).unwrap();
        assert_eq!(s.month(OWNER, december()).await.unwrap()[0].1.len(), 2);

        fs::write(kept.join("kept.json"), b"{").unwrap();
        let rows = s.month(OWNER, december()).await.unwrap();
        assert!(matches!(
            rows[0].0.state,
            VendorState::Broken {
                kind: RefusalKind::Store,
                ..
            }
        ));
        assert_eq!(v.targets().len(), asked, "nothing was fetched over it");
        // And nothing is marked saved in a list that does not read.
        let refused = saved(&s, december(), &[("acme-cloud", "inv-11")]);
        assert_eq!(kind(&refused), Some(RefusalKind::Store));

        // A need list that does not read is a refusal, never no list.
        fs::write(tmp.path().join("vault/months/2026-12/need.json"), b"[").unwrap();
        let refused = s.month(OWNER, december()).await.unwrap_err();
        assert_eq!(kind(&refused), Some(RefusalKind::Store));
    }

    /// Who may ask is the kernel's word on the caller. A call for a
    /// month has no place for a vendor, and a list holds only names a
    /// vendor can have.
    #[tokio::test]
    async fn a_month_is_the_owners_and_a_call_for_it_names_no_vendor() {
        let v = vendor(listed).await;
        let tmp = tempfile::tempdir().unwrap();
        let s = Arc::new(ready(tmp.path(), v.port, OWNER));
        let stranger = 7;
        let list = Request::Need {
            period: december(),
            vendors: vec!["acme-cloud".into()],
        };
        let said = Request::Saved {
            period: december(),
            files: vec![],
        };
        for request in [list, said] {
            let refused = s.answer(stranger, request, None);
            assert_eq!(kind(&refused), Some(RefusalKind::NotAllowed));
        }
        assert!(!tmp.path().join("vault/months").exists());
        need(&s, december(), &["acme-cloud"]);
        let refused = s.month(stranger, december()).await.unwrap_err();
        assert_eq!(kind(&refused), Some(RefusalKind::NotAllowed));
        assert!(v.targets().is_empty());
        // Root is answered, as for a listing.
        assert_eq!(s.month(0, december()).await.unwrap().len(), 1);

        // The slow request is not answered through the locked door.
        let through = s.answer(OWNER, Request::Month { period: december() }, None);
        assert_eq!(kind(&through), Some(RefusalKind::Protocol));

        assert!(serde_json::from_str::<Request>(r#"{"op":"month","period":"2026-12"}"#).is_ok());
        for named in [
            r#"{"op":"month","period":"2026-12","vendor":"acme-cloud"}"#,
            r#"{"op":"month","period":"2026-12","vendors":["acme-cloud"]}"#,
            r#"{"op":"month","period":"December"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(named).is_err(), "{named}");
        }

        let many: Vec<String> = (0..=MAX_NEEDED).map(|n| format!("vendor-{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        for bad in [&["../acme"][..], &[""], &["Acme Cloud"], &["a/b"], &many] {
            let refused = need(&s, Period::parse("2027-01").unwrap(), bad);
            assert_eq!(kind(&refused), Some(RefusalKind::Invalid), "{bad:?}");
        }
        assert!(!tmp.path().join("vault/months/2027-01").exists());
        // A month that needs no vendor is a list, with nobody on it.
        let january = Period::parse("2027-01").unwrap();
        assert_eq!(need(&s, january, &[]), Response::Needed { vendors: vec![] });
        assert!(s.month(OWNER, january).await.unwrap().is_empty());
    }

    /// Over the socket a month is rows and then the files, and the
    /// connection is good for the next request.
    #[tokio::test(flavor = "multi_thread")]
    async fn over_the_socket_a_month_is_rows_and_then_its_files() {
        let v = vendor(listed).await;
        let tmp = tempfile::tempdir().unwrap();
        let me = mine(tmp.path());
        let (socket, _stop) = served(ready(tmp.path(), v.port, me), tmp.path()).await;
        let (stored, rows, noted, after, entries) = tokio::task::spawn_blocking(move || {
            let mut client = Client::connect(&socket).unwrap();
            let stored = client.need(december(), &["acme-cloud".to_string()]);
            let rows = client.month(december()).unwrap();
            let written: Vec<SavedFile> = rows
                .iter()
                .flat_map(|(row, _)| {
                    row.files.iter().map(|file| SavedFile {
                        vendor: row.vendor.clone(),
                        id: file.id.clone(),
                    })
                })
                .collect();
            let noted = client.saved(december(), &written);
            let after = client.month(december()).unwrap();
            let entries = client.list().map(|listing| listing.entries.len());
            (stored, rows, noted, after, entries)
        })
        .await
        .unwrap();
        assert_eq!(stored, Ok(vec!["acme-cloud".to_string()]));
        assert_eq!(rows[0].0.state, VendorState::Fetched);
        assert_eq!(rows[0].1[0], b"%PDF-1.7 november");
        assert_eq!(rows[0].1[1], b"%PDF-1.7 november, the second");
        assert_eq!(noted, Ok(()));
        assert!(after[0].1.is_empty());
        assert_eq!(after[0].0.saved, 2);
        assert_eq!(entries, Ok(1));
    }

    /// The client sets nothing aside on a service's say-so: rows that
    /// name more than a month hands over are refused before a file is
    /// read.
    #[test]
    fn the_client_bounds_what_a_month_may_name_before_it_reads_a_file() {
        use std::io::Read;
        let file = |len: usize| Fetched {
            id: "inv-1".into(),
            period: december(),
            amount_cents: None,
            len,
        };
        let row = |files: Vec<Fetched>| VendorRow {
            vendor: "acme-cloud".into(),
            state: VendorState::Fetched,
            files,
            later: 0,
            saved: 0,
        };
        let each_fits_and_the_sum_does_not = (0..4).map(|_| row(vec![file(MAX_FILE)])).collect();
        let mut no_name = file(1);
        no_name.id = "../inv-1".into();
        let cases: [Vec<VendorRow>; 5] = [
            vec![row(vec![no_name])],
            vec![row(vec![file(MAX_FILE + 1)])],
            vec![row(vec![file(1); MAX_INVOICES + 1])],
            vec![row(vec![]); MAX_NEEDED + 1],
            each_fits_and_the_sum_does_not,
        ];
        for vendors in cases {
            let tmp = tempfile::tempdir().unwrap();
            let socket = tmp.path().join("s.sock");
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let text = serde_json::to_vec(&Response::Month { vendors }).unwrap();
            let service = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut len = [0u8; 4];
                stream.read_exact(&mut len).unwrap();
                let mut request = vec![0u8; u32::from_be_bytes(len) as usize];
                stream.read_exact(&mut request).unwrap();
                stream
                    .write_all(&(text.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&text).unwrap();
                let _ = stream.read(&mut [0u8; 1]);
            });
            let mut client = Client::connect(&socket).unwrap();
            let refused = client.month(december()).unwrap_err();
            assert_eq!(refused.kind, RefusalKind::Protocol);
            assert!(
                refused.message.contains("more than a month hands over")
                    || refused.message.contains("not a plain name"),
                "{}",
                refused.message
            );
            assert!(client.list().is_err());
            drop(client);
            service.join().unwrap();
        }
    }

    /// A row crosses as one flat object, and a state a later build
    /// added still reads.
    #[test]
    fn a_row_from_a_later_build_still_reads() {
        let row = VendorRow {
            vendor: "acme-cloud".into(),
            state: VendorState::Broken {
                kind: RefusalKind::Vendor,
                message: "x".into(),
            },
            files: vec![],
            later: 0,
            saved: 1,
        };
        let text = serde_json::to_string(&row).unwrap();
        assert_eq!(
            text,
            r#"{"vendor":"acme-cloud","state":"broken","kind":"vendor","message":"x","files":[],"later":0,"saved":1}"#
        );
        assert_eq!(serde_json::from_str::<VendorRow>(&text).unwrap(), row);
        let later = r#"{"vendor":"acme-cloud","state":"waiting_on_owner","where":"the page","files":[],"later":0,"saved":0}"#;
        assert_eq!(
            serde_json::from_str::<VendorRow>(later).unwrap().state,
            VendorState::Unknown
        );
    }
}
