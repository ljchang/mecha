//! The one process that opens the store, and who it answers.
//!
//! Nothing tells two processes of one user apart at a socket, so the
//! service does not try. It asks the kernel which user is on the other
//! end and answers by that:
//!
//! - **The owner's processes may add, list and check.** A new entry gives
//!   whoever adds it nothing: the value was theirs, it can never be read
//!   back, and it is not used until it is approved.
//! - **Only user 0 may approve or remove.** That is `sudo mecha-vault
//!   approve`, and `sudo` is the proof a step-1 machine has that the owner
//!   is present: a process of the owner's cannot pass it without the
//!   owner's password (docs/VAULT-DESIGN.md §3, V17).
//! - **Anyone else is refused everything.**
//!
//! So an owner who is user 0 has no proof to give, and the service does
//! not start for one.

use crate::attach::{self, Answer, Limits, Net};
use crate::definition::Definitions;
use crate::entry::{Digest, Entry, EntryId, Handle, Method, NewEntry};
use crate::fetch::{FetchLimits, NotFetched, BUDGET};
use crate::proto::BrowserStatus;
use crate::proto::{Fetched, RefusalKind, Request, Response, MAX_FRAME};
use crate::seal::{Secret, MAX_SECRET};
use crate::store::{Refusal, Store};
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use zeroize::Zeroizing;

/// How long a connection may sit between frames before it is closed.
/// Nothing honest is slow here, because no person is ever between two
/// frames: the command opens a connection for each request and has none
/// open while its owner reads or types.
const IDLE: Duration = Duration::from_secs(30);

pub struct Service {
    pub(crate) store: Arc<Mutex<Store>>,
    owner: u32,
    pub(crate) now: fn() -> u64,
    idle: Duration,
    /// Where the vendors' definitions are, and whose the directory and
    /// its files must be. `None` is a vault with no vendors.
    vendors: Option<(PathBuf, u32)>,
    /// The browser signed-in sites use, where the vault keeps one.
    browser: Option<Arc<Mutex<BrowserStatus>>>,
    /// The vault's own page, where it has one.
    pub(crate) door: Option<Arc<crate::page::Door>>,
    /// How a vendor is reached: the system's resolver and the list of
    /// internal addresses, except in a test.
    pub(crate) net: Net,
    pub(crate) fetch_limits: FetchLimits,
    /// The months' need lists, what was fetched for them, and the
    /// fetches running.
    pub(crate) months: crate::month::Months,
    pub(crate) signings: crate::signing::Signings,
    /// The passes traded secrets were given, until they run out.
    pub(crate) passes: crate::lookup::Passes,
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// What an approval is for when an entry has no built-in definition: the
/// entry as listed, and nothing more.
pub fn listed_only() -> Digest {
    Digest::of(b"mecha-vault: the entry as listed, v1")
}

/// What an approval of `handle` has to be for, by these definitions.
pub(crate) fn approved_for(definitions: &Definitions, handle: &Handle) -> Result<Digest, Refusal> {
    match definitions.of(handle) {
        Ok(Some(definition)) => Ok(definition.digest()),
        Ok(None) => Ok(listed_only()),
        Err(unreadable) => Err(Refusal::Unreadable(unreadable)),
    }
}

impl Service {
    /// `owner` is the user whose processes may add and list. User 0 is
    /// refused: where the owner is root every process passes the check
    /// that approval rests on, and a vault that started anyway would call
    /// that approved.
    pub fn new(store: Store, owner: u32) -> Result<Service, String> {
        if owner == 0 {
            return Err(
                "the vault's owner cannot be user 0: approval is proven by becoming user 0, \
                 which would then prove nothing"
                    .into(),
            );
        }
        Ok(Service {
            months: crate::month::Months::under(store.dir()),
            store: Arc::new(Mutex::new(store)),
            owner,
            now: unix_now,
            idle: IDLE,
            vendors: None,
            browser: None,
            door: None,
            signings: Default::default(),
            passes: Default::default(),
            net: Net::system(),
            fetch_limits: FetchLimits::default(),
        })
    }

    #[cfg(test)]
    fn at(mut self, now: fn() -> u64) -> Service {
        self.now = now;
        self
    }

    /// A made-up network and small limits, for a test that listens on
    /// loopback.
    #[cfg(test)]
    pub(crate) fn reaching(mut self, net: Net, limits: FetchLimits) -> Service {
        self.net = net;
        self.fetch_limits = limits;
        self
    }

    /// A shorter wait for a month's fetches and a smaller answer, for a
    /// test of either.
    #[cfg(test)]
    pub(crate) fn months(mut self, wait: Duration, handed: usize) -> Service {
        self.months.wait = wait;
        self.months.handed = handed;
        self
    }

    /// Another wait between frames than the service's own.
    pub fn idle(mut self, idle: Duration) -> Service {
        self.idle = idle;
        self
    }

    /// The directory the vendors' definitions are read from, and the
    /// user it and its files must belong to: root, except in a test.
    ///
    /// It is read again for each request that needs it. A definition is
    /// a few small files and a request is rare, and a copy kept from
    /// start would go on describing a file root has since replaced.
    pub fn vendors(mut self, dir: PathBuf, whose: u32) -> Service {
        self.vendors = Some((dir, whose));
        self
    }

    /// What is known of the vault's own browser, by whoever keeps it.
    pub fn browser(mut self, known: Arc<Mutex<BrowserStatus>>) -> Service {
        self.browser = Some(known);
        self
    }

    /// The vault's own page, which gives out a code to enrol with.
    pub fn door(mut self, door: Arc<crate::page::Door>) -> Service {
        self.door = Some(door);
        self
    }

    /// Runs one act on the store, alone with it. What a passkey was
    /// checked for is the caller's to have settled.
    pub(crate) fn with_store<T>(&self, act: impl FnOnce(&Store, &Definitions, u64) -> T) -> T {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        act(&store, &self.definitions(), (self.now)())
    }

    pub(crate) fn definitions(&self) -> Definitions {
        match &self.vendors {
            Some((dir, whose)) => Definitions::load(dir, *whose),
            None => Definitions::default(),
        }
    }

    /// What an approval of this entry has to be for, as things stand:
    /// its vendor's definition, or the entry as listed when the vendor
    /// has none. `Err` when there is a definition that cannot be read,
    /// which is not the same as there being none.
    fn approved_for(&self, handle: &Handle) -> Result<Digest, Refusal> {
        approved_for(&self.definitions(), handle)
    }

    pub(crate) fn site_forgetter(&self) -> Option<crate::page::live::Forgetter> {
        self.door.as_ref()?.forgetter.clone()
    }

    pub(crate) fn site_opener(&self) -> Option<crate::page::live::Opener> {
        self.door.as_ref()?.opener()
    }

    /// Answers a sign-in from the user `peer`. It waits on a site, so it is
    /// not among what [`Service::answer`] does.
    async fn signing(&self, peer: u32, request: &Request, secret: Option<Secret>) -> Response {
        if !self.may(peer, request) {
            return Response::refused(
                RefusalKind::NotAllowed,
                "the vault answers its owner, and this is another user",
            );
        }
        match request {
            Request::SignIn { site } => self.sign_in(site).await,
            Request::SignInWith { turn, form } => self.sign_in_with(turn, form).await,
            Request::SignInEmailed { turn, .. } => self.emailed(turn, secret.as_ref()).await,
            Request::Held { site }
            | Request::HeldAnswer { site, .. }
            | Request::HeldRefuse { site, .. } => self.held(site, request).await,
            Request::ReadSite { site } => self.read_site(site).await,
            Request::ReadStep { turn, step } => self.read_step(turn, step).await,
            Request::ReadEnd { turn } => self.read_end(turn).await,
            _ => Response::refused(RefusalKind::Protocol, "that is not a sign-in"),
        }
    }

    pub(crate) fn may(&self, peer: u32, request: &Request) -> bool {
        match request {
            Request::Approve { .. }
            | Request::Remove { .. }
            | Request::Invite
            | Request::ForgetPasskey { .. } => peer == 0,
            Request::Add { .. }
            | Request::List
            | Request::Get { .. }
            | Request::Check { .. }
            | Request::Definitions
            | Request::Browser
            | Request::Page
            | Request::Passkeys
            | Request::Fetch { .. }
            | Request::Lookup { .. }
            | Request::Need { .. }
            | Request::Month { .. }
            | Request::SignIn { .. }
            | Request::SignInWith { .. }
            | Request::SignInEmailed { .. }
            | Request::Sites
            | Request::ReadSite { .. }
            | Request::ReadStep { .. }
            | Request::Held { .. }
            | Request::HeldAnswer { .. }
            | Request::HeldRefuse { .. }
            | Request::ReadEnd { .. }
            | Request::Saved { .. } => peer == 0 || peer == self.owner,
        }
    }

    /// Answers one request from the user `peer`. `secret` is the value
    /// that followed an add on the wire, and is `None` for anything else.
    pub fn answer(&self, peer: u32, request: Request, secret: Option<Secret>) -> Response {
        if !self.may(peer, &request) {
            let why = match request {
                Request::Approve { .. }
                | Request::Remove { .. }
                | Request::Invite
                | Request::ForgetPasskey { .. } => {
                    "this needs the owner's password: run it with sudo"
                }
                _ => "the vault answers its owner, and this is another user",
            };
            return Response::refused(RefusalKind::NotAllowed, why);
        }
        // A month's list and what is kept for it are not the store's,
        // and neither waits on it.
        let request = match request {
            Request::Need { period, vendors } => return self.months.need(period, vendors),
            Request::Saved { period, files } => return self.months.saved(period, &files),
            Request::Browser => {
                let known = self.browser.as_ref();
                return Response::Browser {
                    browser: known.map(|k| k.lock().unwrap_or_else(|e| e.into_inner()).clone()),
                };
            }
            Request::Page => {
                let door = self.door.as_ref();
                return Response::Page {
                    address: door.and_then(|d| d.address()).map(str::to_string),
                    configured: door.is_some(),
                };
            }
            Request::Invite => {
                return match &self.door {
                    None => Response::refused(
                        RefusalKind::Invalid,
                        "the vault has no page; the installer's --page gives it one",
                    ),
                    Some(door) => match door.address().map(|page| (page, door.invite())) {
                        None => Response::refused(
                            RefusalKind::Invalid,
                            "the vault's page could not have its port, so there is nowhere to \
                             use a code; the vault's log says why",
                        ),
                        Some((page, Ok(code))) => Response::Invited {
                            code,
                            page: page.into(),
                        },
                        Some((_, Err(why))) => Response::refused(RefusalKind::Store, why),
                    },
                }
            }
            request => request,
        };
        // One request at a time: the store's writes are each whole, and
        // this is what keeps two of them from interleaving.
        let store = match self.store.lock() {
            Ok(store) => store,
            Err(poisoned) => poisoned.into_inner(),
        };
        let now = (self.now)();
        match (request, secret) {
            (Request::Add { entry, .. }, Some(secret)) => {
                // An entry its vendor's definition does not describe
                // could never be approved. Said now, and the value is
                // not kept.
                if let Some(refused) = misfit(&self.definitions(), &entry) {
                    return refused;
                }
                match store.add(entry, secret, now) {
                    Ok(entry) => Response::Added { entry },
                    Err(refusal) => refusal.into(),
                }
            }
            (Request::Add { .. }, None) => {
                Response::refused(RefusalKind::Protocol, "an add came with no value")
            }
            (
                Request::Approve {
                    handle,
                    shown,
                    definition,
                },
                _,
            ) => approve(
                &store,
                &self.definitions(),
                &handle,
                &shown,
                definition.as_ref(),
                now,
            ),
            (Request::Remove { handle }, _) => match store.remove(&handle) {
                Ok(()) => Response::Removed,
                Err(refusal) => refusal.into(),
            },
            (Request::List, _) => match store.list() {
                Ok(listing) => Response::Listing { listing },
                Err(refusal) => refusal.into(),
            },
            (Request::Get { handle }, _) => match store.get(&handle) {
                Ok(listed) => Response::Entry { listed },
                Err(refusal) => refusal.into(),
            },
            (Request::Check { handle }, _) => match store.check(&handle) {
                Ok(()) => Response::Opens,
                Err(refusal) => refusal.into(),
            },
            (Request::Passkeys, _) => match store.passkeys() {
                Ok(keys) => Response::Passkeys { keys },
                Err(refusal) => refusal.into(),
            },
            (Request::ForgetPasskey { id }, _) => match store.forget(&id) {
                Ok(()) => Response::Forgotten,
                Err(refusal) => refusal.into(),
            },
            (Request::Sites, _) => match store.sites() {
                Ok(sites) => Response::Sites {
                    names: sites.into_iter().map(|site| site.name).collect(),
                },
                Err(e) => e.into(),
            },
            (Request::Definitions, _) => Response::Definitions {
                definitions: self.definitions(),
            },
            // A fetch waits on a vendor, and nothing here waits while it
            // holds the store. The connection answers it (`fetched`).
            (
                Request::Fetch { .. }
                | Request::Lookup { .. }
                | Request::Month { .. }
                | Request::SignIn { .. }
                | Request::SignInWith { .. }
                | Request::SignInEmailed { .. }
                | Request::ReadSite { .. }
                | Request::ReadStep { .. }
                | Request::Held { .. }
                | Request::HeldAnswer { .. }
                | Request::HeldRefuse { .. }
                | Request::ReadEnd { .. },
                _,
            ) => Response::refused(
                RefusalKind::Protocol,
                "what waits on a site is answered on its connection",
            ),
            (
                Request::Need { .. }
                | Request::Saved { .. }
                | Request::Browser
                | Request::Page
                | Request::Invite,
                _,
            ) => {
                unreachable!("answered above, before the store is taken")
            }
        }
    }

    /// Answers a fetch from the user `peer`: the invoices, or why not.
    /// The whole of it is bounded by [`BUDGET`].
    pub async fn fetched(
        &self,
        peer: u32,
        vendor: &str,
        period: crate::fetch::Period,
    ) -> Result<Vec<crate::fetch::Invoice>, Box<Response>> {
        let request = Request::Fetch {
            vendor: vendor.to_string(),
            period,
        };
        if !self.may(peer, &request) {
            return Err(Box::new(Response::refused(
                RefusalKind::NotAllowed,
                "the vault answers its owner, and this is another user",
            )));
        }
        self.fetch_bounded(vendor, crate::fetch::Which::Invoiced(period))
            .await
            .map_err(|why| Box::new(why.into()))
    }

    /// One whole fetch as the service makes it, bounded by [`BUDGET`].
    pub(crate) async fn fetch_bounded(
        &self,
        vendor: &str,
        which: crate::fetch::Which,
    ) -> Result<Vec<crate::fetch::Invoice>, NotFetched> {
        let fetch = self.fetch_as(&self.net, vendor, which, &self.fetch_limits);
        match tokio::time::timeout(BUDGET, fetch).await {
            Ok(done) => done,
            Err(_) => Err(NotFetched::TookTooLong),
        }
    }
}

/// Why the vault did not make a request: the entry would not be used, or
/// the request would not be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotSent {
    Entry(Refusal),
    Request(attach::Refused),
}

impl fmt::Display for NotSent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotSent::Entry(why) => write!(f, "{why}"),
            NotSent::Request(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for NotSent {}

impl Service {
    /// Makes one request an approved entry lists, with its token on it.
    ///
    /// The first caller is the vault's own work, the fetch of an invoice.
    /// **The socket has no request for it.** What the socket takes is a
    /// fetch (`Request::Fetch`), where a caller says a vendor and a month
    /// and never a request, and a lookup (`Request::Lookup`), where it
    /// says one of the reads the vendor's definition lists
    /// (`lookup.rs`). The design's streamed door for any method
    /// (docs/VAULT-DESIGN.md §3, V7) waits for a client that needs it.
    ///
    /// The store is held only while the value is taken out, never across
    /// the request, so a slow vendor does not stop an add or a listing.
    pub async fn attach(
        &self,
        net: &Net,
        handle: &Handle,
        method: Method,
        target: &str,
        limits: &Limits,
    ) -> Result<Answer, NotSent> {
        // The definition as it is now. An entry approved for another,
        // or for none, is not the approved one.
        let approved_for = self.approved_for(handle).map_err(NotSent::Entry)?;
        self.attach_for(net, handle, &approved_for, method, target, limits)
            .await
    }

    /// The same, for a caller that has read the definition itself and
    /// is making that definition's requests: the approval must be for
    /// `approved_for`, whatever the directory holds by now.
    pub(crate) async fn attach_for(
        &self,
        net: &Net,
        handle: &Handle,
        approved_for: &Digest,
        method: Method,
        target: &str,
        limits: &Limits,
    ) -> Result<Answer, NotSent> {
        let (entry, secret) = self.taken(handle, approved_for, method, target)?;
        attach::send(net, &entry, &secret, method, target, limits)
            .await
            .map_err(NotSent::Request)
    }

    /// The approved entry and its value, for one request it lists. One
    /// use is counted.
    pub(crate) fn taken(
        &self,
        handle: &Handle,
        approved_for: &Digest,
        method: Method,
        target: &str,
    ) -> Result<(Entry, Secret), NotSent> {
        let store = match self.store.lock() {
            Ok(store) => store,
            Err(poisoned) => poisoned.into_inner(),
        };
        // Checked before the value is taken: a request the entry does
        // not list is not a use, and is not counted as one.
        let entry = store.usable(handle, approved_for).map_err(NotSent::Entry)?;
        if !entry.admits(method, target) {
            return Err(NotSent::Request(attach::Refused::NotListed {
                method,
                target: target.to_string(),
            }));
        }
        store
            .take(handle, approved_for, (self.now)())
            .map_err(NotSent::Entry)
    }
}

/// The refusal for an entry its vendor's definition does not allow.
/// `None` for the entry the definition describes, and for any entry when
/// the vendor has no definition.
fn misfit(definitions: &Definitions, entry: &NewEntry) -> Option<Response> {
    match definitions.of(&entry.handle) {
        Ok(None) => None,
        Ok(Some(definition)) => match Entry::make(entry.clone(), EntryId([0; 16]), 0) {
            Ok(made) if !definition.describes(&made) => Some(Response::refused(
                RefusalKind::Definition,
                format!(
                    "{} has a definition, and this is not the entry it describes: add it with \
                     no --origin, --use, --hop or --as",
                    definition.vendor
                ),
            )),
            // Described, or not an entry at all, which the store says.
            _ => None,
        },
        Err(unreadable) => Some(Response::refused(
            RefusalKind::Definition,
            format!(
                "the definition for {} is not usable: {unreadable}",
                entry.handle.vendor()
            ),
        )),
    }
}

/// Approves the entry the owner was shown, for the definition shown with
/// it, or nothing. Between what the owner read and this request the
/// entry can have been made anew and the definition's file replaced, and
/// an approval of "whatever is there now" would be for something the
/// owner never saw.
pub(crate) fn approve(
    store: &Store,
    definitions: &Definitions,
    handle: &Handle,
    shown: &Digest,
    shown_definition: Option<&Digest>,
    now: u64,
) -> Response {
    let listed = match store.get(handle) {
        Ok(listed) => listed,
        Err(refusal) => return refusal.into(),
    };
    if listed.entry.binding() != *shown {
        return Response::refused(
            RefusalKind::NotWhatWasShown,
            format!("the entry {handle} is not the one that was shown; look at it again"),
        );
    }
    let approved_for = match definitions.of(handle) {
        // A definition that cannot be read is not the absence of one:
        // approving the entry "as listed" here would be an approval the
        // owner gave without the definition in front of them.
        Err(unreadable) => {
            return Response::refused(
                RefusalKind::Definition,
                format!(
                    "the definition for {} is not usable, so nothing is approved against it: \
                     {unreadable}",
                    handle.vendor()
                ),
            )
        }
        Ok(None) if shown_definition.is_some() => {
            return Response::refused(
                RefusalKind::NotWhatWasShown,
                format!(
                    "{} has no definition now, and one was shown; look at it again",
                    handle.vendor()
                ),
            )
        }
        Ok(None) => listed_only(),
        Ok(Some(definition)) if !definition.describes(&listed.entry) => {
            return Response::refused(
                RefusalKind::Definition,
                format!(
                    "the entry {handle} is not the one {}'s definition describes; remove it \
                     and add it again",
                    definition.vendor
                ),
            )
        }
        Ok(Some(definition)) if shown_definition != Some(&definition.digest()) => {
            return Response::refused(
                RefusalKind::NotWhatWasShown,
                format!(
                    "the definition for {} is not the one that was shown; look at it again",
                    definition.vendor
                ),
            )
        }
        Ok(Some(definition)) => definition.digest(),
    };
    match store.approve(handle, &approved_for, now) {
        Ok(entry) => Response::Approved { entry },
        Err(refusal) => refusal.into(),
    }
}

async fn read_frame(stream: &mut UnixStream) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match stream.read_exact(&mut len).await {
        Ok(_) => {}
        // The other end is done.
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::other("the frame is larger than any request"));
    }
    let mut frame = vec![0u8; len];
    stream.read_exact(&mut frame).await?;
    Ok(Some(frame))
}

async fn write_frame(stream: &mut UnixStream, response: &Response) -> io::Result<()> {
    let text = serde_json::to_vec(response).map_err(io::Error::other)?;
    stream.write_all(&(text.len() as u32).to_be_bytes()).await?;
    stream.write_all(&text).await?;
    stream.flush().await
}

/// One connection, until the other end closes it or sends something that
/// cannot be read. After a frame that does not parse the stream's place
/// is unknown, so the connection ends with the refusal.
pub(crate) async fn connection(service: Arc<Service>, mut stream: UnixStream) -> io::Result<()> {
    let peer = stream.peer_cred()?.uid();
    loop {
        let frame = match tokio::time::timeout(service.idle, read_frame(&mut stream)).await {
            Ok(Ok(Some(frame))) => frame,
            Ok(Ok(None)) | Err(_) => return Ok(()),
            Ok(Err(e)) => {
                let _ = write_frame(
                    &mut stream,
                    &Response::refused(RefusalKind::Protocol, e.to_string()),
                )
                .await;
                return Ok(());
            }
        };
        let request: Request = match serde_json::from_slice(&frame) {
            Ok(request) => request,
            Err(e) => {
                // serde's words can quote the input. A request holds no
                // value, so there is nothing in them to keep back.
                let refused = Response::refused(RefusalKind::Protocol, e.to_string());
                let _ = write_frame(&mut stream, &refused).await;
                return Ok(());
            }
        };
        let secret = match &request {
            Request::Add { secret_len, .. } | Request::SignInEmailed { secret_len, .. } => {
                if *secret_len == 0 || *secret_len > MAX_SECRET {
                    // Refused before a byte of it is read.
                    let refused = Response::refused(
                        RefusalKind::Invalid,
                        format!("a secret is 1 to {MAX_SECRET} bytes"),
                    );
                    let _ = write_frame(&mut stream, &refused).await;
                    return Ok(());
                }
                let mut value = Zeroizing::new(vec![0u8; *secret_len]);
                match tokio::time::timeout(service.idle, stream.read_exact(&mut value)).await {
                    Ok(Ok(_)) => {}
                    // A value that stopped short is not stored short.
                    _ => return Ok(()),
                }
                match Secret::new(std::mem::take(&mut *value)) {
                    Ok(secret) => Some(secret),
                    Err(e) => {
                        let _ =
                            write_frame(&mut stream, &Response::refused(RefusalKind::Invalid, e.0))
                                .await;
                        return Ok(());
                    }
                }
            }
            _ => None,
        };
        if let Request::Fetch { vendor, period } = &request {
            match service.fetched(peer, vendor, *period).await {
                Err(refused) => write_frame(&mut stream, &refused).await?,
                Ok(invoices) => {
                    let rows = invoices
                        .iter()
                        .map(|invoice| Fetched {
                            id: invoice.id.clone(),
                            period: invoice.period,
                            amount_cents: invoice.amount_cents,
                            len: invoice.file.len(),
                        })
                        .collect();
                    write_frame(&mut stream, &Response::Fetched { invoices: rows }).await?;
                    // The files follow the frame, as a value follows an
                    // add: never inside the JSON.
                    for invoice in &invoices {
                        stream.write_all(&invoice.file).await?;
                    }
                    stream.flush().await?;
                }
            }
            continue;
        }
        if let Request::Lookup { vendor, target } = &request {
            match service.looked(peer, vendor, target).await {
                Err(refused) => write_frame(&mut stream, &refused).await?,
                Ok((status, body)) => {
                    let len = body.len();
                    write_frame(&mut stream, &Response::Looked { status, len }).await?;
                    stream.write_all(&body).await?;
                    stream.flush().await?;
                }
            }
            continue;
        }
        if let Request::Month { period } = &request {
            match service.month(peer, *period).await {
                Err(refused) => write_frame(&mut stream, &refused).await?,
                Ok(rows) => {
                    let vendors = rows.iter().map(|(row, _)| row.clone()).collect();
                    write_frame(&mut stream, &Response::Month { vendors }).await?;
                    for file in rows.iter().flat_map(|(_, files)| files) {
                        stream.write_all(file).await?;
                    }
                    stream.flush().await?;
                }
            }
            continue;
        }
        if matches!(
            request,
            Request::SignIn { .. }
                | Request::SignInWith { .. }
                | Request::SignInEmailed { .. }
                | Request::ReadSite { .. }
                | Request::ReadStep { .. }
                | Request::Held { .. }
                | Request::HeldAnswer { .. }
                | Request::HeldRefuse { .. }
                | Request::ReadEnd { .. }
        ) {
            // In a task of its own: a site closes cleanly whoever hangs up.
            let signing = service.clone();
            let step = tokio::spawn(async move { signing.signing(peer, &request, secret).await });
            let answer = step.await.map_err(io::Error::other)?;
            let written = write_frame(&mut stream, &answer).await;
            if let (
                Err(_),
                Response::Read {
                    read: crate::reading::Read::Page { turn, .. },
                },
            ) = (&written, &answer)
            {
                // Nobody has its turn, so nobody could go on with it or end it.
                service.read_end(turn).await;
            }
            written?;
            continue;
        }
        // The store's work is short and on disk; it runs where it will
        // not hold up another connection's reads.
        let answering = service.clone();
        let response = tokio::task::spawn_blocking(move || answering.answer(peer, request, secret))
            .await
            .map_err(io::Error::other)?;
        write_frame(&mut stream, &response).await?;
    }
}

/// Answers connections until `stop` resolves. Each connection is its own
/// task, and one that fails ends alone.
pub async fn serve(
    listener: UnixListener,
    service: Arc<Service>,
    stop: impl std::future::Future<Output = ()>,
) -> io::Result<()> {
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _ = &mut stop => return Ok(()),
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let service = service.clone();
                tokio::spawn(async move {
                    let _ = connection(service, stream).await;
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Client, Refused};
    use crate::entry::{NewEntry, Origin, Use};
    use crate::seal::Key;
    use crate::store::Standing;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    const CANARY: &str = "canary-51c0ffee77aa90b3";
    const OWNER: u32 = 4242;
    const STRANGER: u32 = 4343;

    fn handle() -> Handle {
        Handle::parse("acme-cloud/api_token").unwrap()
    }

    fn token() -> NewEntry {
        NewEntry {
            handle: handle(),
            username: Some("lab@example.org".into()),
            origins: vec![Origin::parse("https://api.example.com").unwrap()],
            uses: vec![Use::new(Method::Get, "/v2/invoices/*/pdf", &[]).unwrap()],
            hops: vec![],
            carried: Some(crate::entry::Carried::Bearer),
        }
    }

    fn secret() -> Secret {
        Secret::new(CANARY.as_bytes().to_vec()).unwrap()
    }

    fn service(dir: &Path, owner: u32) -> Service {
        let store = Store::open(&dir.join("vault"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
        Service::new(store, owner).unwrap().at(|| 1000)
    }

    fn add() -> Request {
        Request::Add {
            entry: token(),
            secret_len: CANARY.len(),
        }
    }

    fn kind(response: &Response) -> Option<RefusalKind> {
        match response {
            Response::Refused { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    #[test]
    fn an_owner_who_is_root_has_no_proof_to_give() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("v"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
        let err = Service::new(store, 0).err().expect("user 0 as the owner");
        assert!(err.contains("user 0"), "{err}");
    }

    /// Who may ask for what, every request against every kind of caller.
    #[test]
    fn the_owner_adds_root_approves_and_a_stranger_gets_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let s = service(tmp.path(), OWNER);

        // A stranger: refused before the store is touched.
        for request in [
            add(),
            Request::List,
            Request::Check { handle: handle() },
            Request::Approve {
                definition: None,
                handle: handle(),
                shown: Digest([0; 32]),
            },
            Request::Remove { handle: handle() },
        ] {
            let secret = matches!(request, Request::Add { .. }).then(secret);
            let response = s.answer(STRANGER, request.clone(), secret);
            assert_eq!(
                kind(&response),
                Some(RefusalKind::NotAllowed),
                "{request:?}"
            );
        }
        assert_eq!(
            std::fs::read_dir(tmp.path().join("vault")).unwrap().count(),
            0
        );

        // The owner adds, lists and checks.
        let Response::Added { entry } = s.answer(OWNER, add(), Some(secret())) else {
            panic!("the owner's add was refused");
        };
        assert_eq!(entry.added, 1000);
        assert_eq!(
            s.answer(OWNER, Request::Check { handle: handle() }, None),
            Response::Opens
        );
        let Response::Listing { listing } = s.answer(OWNER, Request::List, None) else {
            panic!("the owner's list was refused");
        };
        assert_eq!(listing.entries[0].standing, Standing::Unapproved);

        // The owner cannot approve or remove, and the refusal says what would.
        let shown = entry.binding();
        for request in [
            Request::Approve {
                definition: None,
                handle: handle(),
                shown,
            },
            Request::Remove { handle: handle() },
        ] {
            let response = s.answer(OWNER, request, None);
            assert_eq!(kind(&response), Some(RefusalKind::NotAllowed));
            assert!(format!("{response:?}").contains("sudo"), "{response:?}");
        }
        let Response::Listing { listing } = s.answer(OWNER, Request::List, None) else {
            panic!()
        };
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].standing, Standing::Unapproved);

        // Root approves, and then removes.
        let approved = s.answer(
            0,
            Request::Approve {
                definition: None,
                handle: handle(),
                shown,
            },
            None,
        );
        assert_eq!(approved, Response::Approved { entry });
        let Response::Listing { listing } = s.answer(0, Request::List, None) else {
            panic!()
        };
        assert_eq!(
            listing.entries[0].standing,
            Standing::Approved {
                definition: listed_only(),
                at: 1000
            }
        );
        assert_eq!(
            s.answer(0, Request::Remove { handle: handle() }, None),
            Response::Removed
        );
        assert_eq!(
            kind(&s.answer(0, Request::Remove { handle: handle() }, None)),
            Some(RefusalKind::NoSuchEntry)
        );
    }

    /// The owner reads a listing, and before the approval lands the entry
    /// is removed and made again by something else. The approval is for
    /// what was shown, so it lands on nothing.
    #[test]
    fn an_approval_is_for_the_entry_that_was_shown() {
        let tmp = tempfile::tempdir().unwrap();
        let s = service(tmp.path(), OWNER);
        let Response::Added { entry: shown } = s.answer(OWNER, add(), Some(secret())) else {
            panic!()
        };
        s.answer(0, Request::Remove { handle: handle() }, None);
        let Response::Added { entry: swapped } = s.answer(
            OWNER,
            add(),
            Some(Secret::new(b"a-strangers-token".to_vec()).unwrap()),
        ) else {
            panic!()
        };
        assert_ne!(shown.binding(), swapped.binding());

        let late = s.answer(
            0,
            Request::Approve {
                definition: None,
                handle: handle(),
                shown: shown.binding(),
            },
            None,
        );
        assert_eq!(kind(&late), Some(RefusalKind::NotWhatWasShown));
        let Response::Listing { listing } = s.answer(0, Request::List, None) else {
            panic!()
        };
        assert_eq!(listing.entries[0].standing, Standing::Unapproved);
    }

    #[test]
    fn nothing_the_service_says_holds_a_value() {
        let tmp = tempfile::tempdir().unwrap();
        let s = service(tmp.path(), OWNER);
        let mut said = String::new();
        let Response::Added { entry } = s.answer(OWNER, add(), Some(secret())) else {
            panic!()
        };
        for (peer, request, value) in [
            (OWNER, add(), Some(secret())),
            (STRANGER, add(), Some(secret())),
            (OWNER, Request::List, None),
            (OWNER, Request::Check { handle: handle() }, None),
            (
                0,
                Request::Approve {
                    definition: None,
                    handle: handle(),
                    shown: entry.binding(),
                },
                None,
            ),
            (0, Request::List, None),
            (0, Request::Remove { handle: handle() }, None),
        ] {
            said.push_str(&serde_json::to_string(&s.answer(peer, request, value)).unwrap());
        }
        assert!(said.contains("acme-cloud/api_token"));
        assert!(!said.contains(CANARY), "a response carried the value");
    }

    /// One entry by name: what the command shows before `approve` and
    /// `remove`, without the listing.
    #[test]
    fn one_entry_is_read_by_name_by_the_owner_or_root_and_nobody_else() {
        let tmp = tempfile::tempdir().unwrap();
        let s = service(tmp.path(), OWNER);
        let Response::Added { entry } = s.answer(OWNER, add(), Some(secret())) else {
            panic!("the add was refused")
        };
        let get = || Request::Get { handle: handle() };
        for peer in [OWNER, 0] {
            let Response::Entry { listed } = s.answer(peer, get(), None) else {
                panic!("no entry for {peer}")
            };
            assert_eq!(listed.entry, entry);
            assert_eq!(listed.standing, Standing::Unapproved);
        }
        let kind = |response: Response| match response {
            Response::Refused { kind, .. } => kind,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            kind(s.answer(STRANGER, get(), None)),
            RefusalKind::NotAllowed
        );
        let missing = Request::Get {
            handle: Handle::parse("other-co/api_token").unwrap(),
        };
        assert_eq!(
            kind(s.answer(OWNER, missing, None)),
            RefusalKind::NoSuchEntry
        );
        // An approval the vault cannot vouch for is the answer, so the
        // owner reads it before being asked to approve.
        let planted = tmp.path().join("vault/acme-cloud.api_token.approval.json");
        std::fs::write(planted, "{}").unwrap();
        assert_eq!(kind(s.answer(0, get(), None)), RefusalKind::Unreadable);
        let text = serde_json::to_string(&s.answer(OWNER, get(), None)).unwrap();
        assert!(!text.contains(CANARY));
    }

    /// The vault's own request: nothing goes out for an entry the owner
    /// has not approved, and a request that does go out is counted.
    #[tokio::test]
    async fn the_vault_attaches_only_an_approved_entry_and_counts_each_use() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let reached = Arc::new(AtomicUsize::new(0));
        let seen = reached.clone();
        let carried = Arc::new(Mutex::new(String::new()));
        let heard = carried.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                seen.fetch_add(1, SeqCst);
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                *heard.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).into_owned();
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n%PDF",
                    )
                    .await;
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let s = service(tmp.path(), OWNER);
        let here = || {
            let mut new = token();
            new.origins = vec![Origin::parse(&format!("https://api.example.com:{port}")).unwrap()];
            new
        };
        let request = Request::Add {
            entry: here(),
            secret_len: CANARY.len(),
        };
        let Response::Added { entry } = s.answer(OWNER, request, Some(secret())) else {
            panic!("the add was refused")
        };
        let net = Net::fixed(vec![("api.example.com", "127.0.0.1".parse().unwrap())]);
        let limits = Limits {
            max_bytes: 1024,
            hop: Duration::from_secs(5),
        };
        let pdf = "/v2/invoices/inv-1/pdf";
        let uses = |s: &Service| {
            let Response::Listing { listing } = s.answer(OWNER, Request::List, None) else {
                panic!("no listing")
            };
            listing.entries[0].counters
        };

        // Not approved: nothing is sent.
        let refused = s.attach(&net, &handle(), Method::Get, pdf, &limits).await;
        assert_eq!(refused, Err(NotSent::Entry(Refusal::NotApproved(handle()))));
        assert_eq!(reached.load(SeqCst), 0);

        let approve = Request::Approve {
            definition: None,
            handle: handle(),
            shown: entry.binding(),
        };
        assert!(matches!(
            s.answer(0, approve, None),
            Response::Approved { .. }
        ));

        // Approved, and a request the entry does not list: nothing is
        // sent and no use is counted.
        let refused = s
            .attach(&net, &handle(), Method::Get, "/v2/account/keys", &limits)
            .await;
        assert!(matches!(
            refused,
            Err(NotSent::Request(attach::Refused::NotListed { .. }))
        ));
        assert_eq!(reached.load(SeqCst), 0);
        assert_eq!(uses(&s).uses, 0);

        // Approved and listed: sent, with the token, and counted.
        let got = s
            .attach(&net, &handle(), Method::Get, pdf, &limits)
            .await
            .unwrap();
        assert_eq!(got.body, b"%PDF");
        assert_eq!(reached.load(SeqCst), 1);
        assert!(carried
            .lock()
            .unwrap()
            .contains(&format!("Bearer {CANARY}")));
        assert_eq!(
            uses(&s),
            crate::store::Counters {
                uses: 1,
                last_used: Some(1000)
            }
        );

        // Removed and made again under the same name: not the approved
        // entry, and nothing is sent for it.
        assert!(matches!(
            s.answer(0, Request::Remove { handle: handle() }, None),
            Response::Removed
        ));
        let again = Request::Add {
            entry: here(),
            secret_len: 5,
        };
        s.answer(OWNER, again, Some(Secret::new(b"other".to_vec()).unwrap()));
        let refused = s.attach(&net, &handle(), Method::Get, pdf, &limits).await;
        assert_eq!(refused, Err(NotSent::Entry(Refusal::NotApproved(handle()))));
        assert_eq!(reached.load(SeqCst), 1);
    }

    /// This process's own user, read off a file it just made, since the
    /// kernel reports the same one for its end of a socket.
    fn me(dir: &Path) -> u32 {
        let probe = dir.join("probe");
        std::fs::write(&probe, b"").unwrap();
        std::fs::metadata(&probe).unwrap().uid()
    }

    async fn serving(dir: &Path, owner: u32) -> (PathBuf, tokio::sync::oneshot::Sender<()>) {
        let path = dir.join("vault.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let service = Arc::new(service(dir, owner));
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(serve(listener, service, async {
            let _ = stopped.await;
        }));
        (path, stop)
    }

    /// The whole path a real add takes: a client, the socket, the kernel's
    /// word on who is asking, and the store.
    #[tokio::test(flavor = "multi_thread")]
    async fn over_the_socket_the_kernel_says_who_is_asking() {
        let tmp = tempfile::tempdir().unwrap();
        let me = me(tmp.path());
        // As root every request is allowed and the owner must be someone
        // else; as anyone else this process is the owner. Both arms
        // assert something, so neither is a skip.
        let owner = if me == 0 { OWNER } else { me };
        let (path, _stop) = serving(tmp.path(), owner).await;

        let dir = tmp.path().to_path_buf();
        tokio::task::spawn_blocking(move || {
            let mut client = Client::connect(&path).unwrap();
            let entry = client.add(&token(), &secret()).unwrap();
            assert_eq!(client.check(&handle()), Ok(()));
            assert_eq!(client.list().unwrap().entries[0].entry, entry);
            assert_eq!(
                client.add(&token(), &secret()).unwrap_err().kind,
                RefusalKind::Exists
            );

            let approval = client.approve(&handle(), &entry.binding(), None);
            if me == 0 {
                assert_eq!(approval, Ok(entry));
            } else {
                assert_eq!(approval.unwrap_err().kind, RefusalKind::NotAllowed);
                assert_eq!(
                    client.remove(&handle()).unwrap_err().kind,
                    RefusalKind::NotAllowed
                );
                assert_eq!(
                    client.list().unwrap().entries[0].standing,
                    Standing::Unapproved
                );
            }

            // What reached the disk is sealed.
            let stored =
                std::fs::read_to_string(dir.join("vault").join("acme-cloud.api_token.entry.json"))
                    .unwrap();
            assert!(!stored.contains(CANARY));
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stranger_on_the_socket_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let me = me(tmp.path());
        if me == 0 {
            // Root is never a stranger; the policy's own test covers one.
            return;
        }
        let (path, _stop) = serving(tmp.path(), me + 1).await;
        tokio::task::spawn_blocking(move || {
            let mut client = Client::connect(&path).unwrap();
            let Refused { kind, .. } = client.add(&token(), &secret()).unwrap_err();
            assert_eq!(kind, RefusalKind::NotAllowed);
            assert_eq!(client.list().unwrap_err().kind, RefusalKind::NotAllowed);
        })
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_dir(tmp.path().join("vault")).unwrap().count(),
            0
        );
    }

    async fn raw(path: &Path, bytes: &[u8]) -> Option<Response> {
        let mut stream = UnixStream::connect(path).await.unwrap();
        stream.write_all(bytes).await.unwrap();
        stream.shutdown().await.unwrap();
        let mut len = [0u8; 4];
        stream.read_exact(&mut len).await.ok()?;
        let mut frame = vec![0u8; u32::from_be_bytes(len) as usize];
        stream.read_exact(&mut frame).await.ok()?;
        serde_json::from_slice(&frame).ok()
    }

    fn framed(json: &str) -> Vec<u8> {
        let mut out = (json.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(json.as_bytes());
        out
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_request_that_cannot_be_read_stores_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let me = me(tmp.path());
        let owner = if me == 0 { OWNER } else { me };
        let (path, _stop) = serving(tmp.path(), owner).await;
        let add = |len: usize| {
            serde_json::to_string(&Request::Add {
                entry: token(),
                secret_len: len,
            })
            .unwrap()
        };

        // Junk, an unknown op, and a frame that claims to be enormous.
        for bytes in [
            framed("{"),
            framed(r#"{"op":"read","handle":"acme-cloud/api_token"}"#),
            (u32::MAX).to_be_bytes().to_vec(),
        ] {
            let response = raw(&path, &bytes).await.expect("a refusal");
            assert_eq!(kind(&response), Some(RefusalKind::Protocol), "{response:?}");
        }
        // A value of no length or too much is refused by its length.
        for len in [0, MAX_SECRET + 1] {
            let response = raw(&path, &framed(&add(len))).await.expect("a refusal");
            assert_eq!(kind(&response), Some(RefusalKind::Invalid), "{len}");
        }
        // A value that stops short is not stored short: the service
        // waits for the rest, the client is gone, and nothing is written.
        let mut short = framed(&add(CANARY.len()));
        short.extend_from_slice(&CANARY.as_bytes()[..5]);
        assert_eq!(raw(&path, &short).await, None);

        assert_eq!(
            std::fs::read_dir(tmp.path().join("vault")).unwrap().count(),
            0
        );

        // And the service is still answering.
        let listing = raw(&path, &framed(r#"{"op":"list"}"#)).await;
        assert!(
            matches!(listing, Some(Response::Listing { .. })),
            "{listing:?}"
        );
    }

    /// A directory of definitions this test's user owns, with `acme`'s.
    fn vendors(tmp: &Path, text: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp.join("vendors");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = dir.join("acme-cloud.json");
        // Written beside and moved in, as an installer does: the file is
        // never there half-written.
        let beside = dir.join(".acme-cloud.json.new");
        std::fs::write(&beside, text).unwrap();
        std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::rename(&beside, &file).unwrap();
        dir
    }

    fn defined(tmp: &Path) -> (Service, crate::definition::Definition) {
        let definition = crate::definition::tests::acme();
        let dir = vendors(tmp, crate::definition::tests::ACME);
        let me = std::fs::metadata(&dir).unwrap().uid();
        (service(tmp, OWNER).vendors(dir, me), definition)
    }

    fn approve_request(entry: &Entry, definition: Option<Digest>) -> Request {
        Request::Approve {
            handle: handle(),
            shown: entry.binding(),
            definition,
        }
    }

    fn nowhere() -> (Net, Limits) {
        let limits = Limits {
            max_bytes: 1024,
            hop: Duration::from_secs(5),
        };
        (Net::fixed(vec![]), limits)
    }

    /// The approval is for the entry and the definition the owner was
    /// shown, together. Every other pairing approves nothing.
    #[test]
    fn an_entry_with_a_definition_is_approved_only_for_the_definition_shown() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, definition) = defined(tmp.path());

        // The owner can read what the vault reads.
        let Response::Definitions { definitions } = s.answer(OWNER, Request::Definitions, None)
        else {
            panic!("no definitions");
        };
        assert_eq!(definitions.found, std::slice::from_ref(&definition));
        assert_eq!(
            kind(&s.answer(STRANGER, Request::Definitions, None)),
            Some(RefusalKind::NotAllowed)
        );

        // An entry stated by hand for a vendor that has a definition is
        // refused when it is added, and nothing is kept.
        assert_eq!(
            kind(&s.answer(OWNER, add(), Some(secret()))),
            Some(RefusalKind::Definition)
        );
        let Response::Listing { listing } = s.answer(OWNER, Request::List, None) else {
            panic!("no listing");
        };
        assert!(listing.entries.is_empty());

        // The entry the definition describes is added.
        let described = Request::Add {
            entry: definition.entry(Some("lab@example.org".into())).unwrap(),
            secret_len: CANARY.len(),
        };
        let Response::Added { entry } = s.answer(OWNER, described, Some(secret())) else {
            panic!("not added");
        };

        // Approved with no definition shown, or with another: nothing.
        let other = Digest::of(b"another definition");
        for shown in [None, Some(other), Some(listed_only())] {
            assert_eq!(
                kind(&s.answer(0, approve_request(&entry, shown), None)),
                Some(RefusalKind::NotWhatWasShown),
                "{shown:?}"
            );
        }
        assert!(matches!(
            s.store.lock().unwrap().get(&handle()).unwrap().standing,
            Standing::Unapproved
        ));

        // With the one shown: approved, and for that definition.
        let approved = s.answer(0, approve_request(&entry, Some(definition.digest())), None);
        assert!(
            matches!(approved, Response::Approved { .. }),
            "{approved:?}"
        );
        let store = s.store.lock().unwrap();
        assert!(store.usable(&handle(), &definition.digest()).is_ok());
        assert_eq!(
            store.usable(&handle(), &listed_only()),
            Err(Refusal::ChangedSinceApproval(handle()))
        );
    }

    /// Root edits the file after the approval: the entry is no longer
    /// the approved one, for any request, until the owner looks again.
    #[tokio::test]
    async fn a_definition_edited_after_the_approval_stops_the_entry_being_used() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, definition) = defined(tmp.path());
        let described = Request::Add {
            entry: definition.entry(None).unwrap(),
            secret_len: CANARY.len(),
        };
        let Response::Added { entry } = s.answer(OWNER, described, Some(secret())) else {
            panic!("not added");
        };
        s.answer(0, approve_request(&entry, Some(definition.digest())), None);
        assert_eq!(s.approved_for(&handle()), Ok(definition.digest()));

        // A change that leaves the entry as it was: only what the charge
        // is called on a statement.
        let edited = crate::definition::tests::ACME.replace("ACMECLOUD.EXAMPLE", "SOMEONE ELSE");
        vendors(tmp.path(), &edited);
        let now = s.approved_for(&handle()).unwrap();
        assert_ne!(now, definition.digest());
        let (net, limits) = nowhere();
        let refused = s
            .attach(&net, &handle(), Method::Get, "/v2/invoices", &limits)
            .await;
        assert_eq!(
            refused.unwrap_err(),
            NotSent::Entry(Refusal::ChangedSinceApproval(handle()))
        );
        // And it is not counted as a use.
        let uses = |s: &Service| {
            s.store
                .lock()
                .unwrap()
                .get(&handle())
                .unwrap()
                .counters
                .uses
        };
        assert_eq!(uses(&s), 0);

        // The old approval cannot be given again for the new file.
        assert_eq!(
            kind(&s.answer(0, approve_request(&entry, Some(definition.digest())), None)),
            Some(RefusalKind::NotWhatWasShown)
        );
        // The new one can.
        assert!(matches!(
            s.answer(0, approve_request(&entry, Some(now)), None),
            Response::Approved { .. }
        ));

        // The file taken away: approved for a definition, there is none.
        std::fs::remove_file(tmp.path().join("vendors/acme-cloud.json")).unwrap();
        assert_eq!(s.approved_for(&handle()), Ok(listed_only()));
        let refused = s
            .attach(&net, &handle(), Method::Get, "/v2/invoices", &limits)
            .await;
        assert_eq!(
            refused.unwrap_err(),
            NotSent::Entry(Refusal::ChangedSinceApproval(handle()))
        );
        assert_eq!(uses(&s), 0);
    }

    /// A definition that cannot be read is not the absence of one. An
    /// approval "as listed" given then would be one the owner gave with
    /// no definition in front of them, and would hold once the file was
    /// taken away.
    #[tokio::test]
    async fn a_definition_that_cannot_be_read_approves_and_sends_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, definition) = defined(tmp.path());
        let described = Request::Add {
            entry: definition.entry(None).unwrap(),
            secret_len: CANARY.len(),
        };
        let Response::Added { entry } = s.answer(OWNER, described, Some(secret())) else {
            panic!("not added");
        };
        s.answer(0, approve_request(&entry, Some(definition.digest())), None);

        vendors(tmp.path(), "{ not a definition");
        assert!(matches!(
            s.approved_for(&handle()),
            Err(Refusal::Unreadable(_))
        ));
        for shown in [None, Some(definition.digest()), Some(listed_only())] {
            assert_eq!(
                kind(&s.answer(0, approve_request(&entry, shown), None)),
                Some(RefusalKind::Definition),
                "{shown:?}"
            );
        }
        let (net, limits) = nowhere();
        let refused = s
            .attach(&net, &handle(), Method::Get, "/v2/invoices", &limits)
            .await;
        assert!(matches!(
            refused.unwrap_err(),
            NotSent::Entry(Refusal::Unreadable(_))
        ));
        // Nor is another entry for that vendor taken in the meantime.
        s.answer(0, Request::Remove { handle: handle() }, None);
        assert_eq!(
            kind(&s.answer(OWNER, add(), Some(secret()))),
            Some(RefusalKind::Definition)
        );
    }

    /// A vendor with no definition is as it was: the entry as listed.
    #[test]
    fn an_entry_with_no_definition_is_approved_as_listed_and_not_for_one() {
        let tmp = tempfile::tempdir().unwrap();
        // The directory is there and holds another vendor's file.
        let dir = vendors(
            tmp.path(),
            &crate::definition::tests::ACME.replace("acme-cloud", "other-co"),
        );
        std::fs::rename(dir.join("acme-cloud.json"), dir.join("other-co.json")).unwrap();
        let me = std::fs::metadata(&dir).unwrap().uid();
        let s = service(tmp.path(), OWNER).vendors(dir, me);
        let Response::Added { entry } = s.answer(OWNER, add(), Some(secret())) else {
            panic!("not added");
        };
        assert_eq!(
            kind(&s.answer(0, approve_request(&entry, Some(listed_only())), None)),
            Some(RefusalKind::NotWhatWasShown)
        );
        assert!(matches!(
            s.answer(0, approve_request(&entry, None), None),
            Response::Approved { .. }
        ));
        assert!(s
            .store
            .lock()
            .unwrap()
            .usable(&handle(), &listed_only())
            .is_ok());
    }
}
