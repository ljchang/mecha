//! The vault's own page (docs/VAULT-DESIGN.md §3, V8, V9): what the owner
//! opens from any of their devices to look into the vault and to approve.
//!
//! It listens on loopback, behind `tailscale serve`, so whoever connects
//! is anyone at all: a process of the owner's, a device on the tailnet.
//! Nothing about the connection is proof. **The proof is the passkey
//! ([`crate::passkey`]), asked for each act and over exactly that act.**
//!
//! - *Unsigned, the page gives its own three files and nothing of the
//!   vault's.* Not even which passkeys are enrolled: a browser finds its
//!   own.
//! - *A signature opens the listing for ten minutes.* The token for it is
//!   kept in the page's memory and sent as a header. No answer sets a
//!   cookie: a cookie is the host's whatever the port, so the web app
//!   could read it.
//! - *The token changes nothing that is there.* Approving, removing,
//!   inviting, forgetting and setting up a site each take a signature of
//!   their own. The token alone asks for a look at a site, in a browser
//!   that holds nothing.
//! - *A value typed on the page is the whole body of its request*, never
//!   inside JSON, as on the vault's socket. The page never gets one back.
//!   What is typed into a site in the live view is sent the same way.
//! - *What is signed is an [`Act`] or a [`Setup`] and carries what was
//!   shown*, so an entry made anew in between is not the one approved. A
//!   `Setup`'s password waits in memory and is written with the signature.

use crate::definition::Definitions;
use crate::enrolled::Site;
use crate::entry::{Digest, Handle, Invalid, Kind, NewEntry};
use crate::passkey::{enrolled, proven, Challenge, Enrolment, Page, Signed};
use crate::proto::Response as Answer;
use crate::seal::Secret;
use crate::service::{approve, Service};
use crate::store::{Enrolled, Refusal, Store, MAX_SITES};
use crate::words;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderName, HeaderValue, CONTENT_TYPE, HOST, ORIGIN};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use zeroize::Zeroize;

pub mod live;

/// How long a code to enrol with is good for.
const INVITED: Duration = Duration::from_secs(10 * 60);
/// How many wrong codes end an invitation. A code is 50 bits, so this is
/// for the log's sake and not what keeps a guess out.
const TRIES: u32 = 10;
/// How long a browser has to answer a challenge: enough to pick up a phone
/// and point it at a code on another screen.
const ASKED: Duration = Duration::from_secs(5 * 60);
/// How often the questions whose time is up are dropped.
const SWEPT: Duration = Duration::from_secs(30);
/// How long one signature shows the listing for.
const OPEN: Duration = Duration::from_secs(10 * 60);
/// The most challenges, and the most open listings, held at once. The
/// oldest gives way, so asking without answering fills nothing. Anyone who
/// reaches the port may ask to open, so those give way only to each other:
/// a flood of them can keep the owner from opening the page, and cannot
/// take away a prompt the owner is already answering for anything else.
const HELD: usize = 64;
/// The largest request there is: a browser's answer to an enrolment.
const MAX_BODY: usize = 64 * 1024;
/// The longest one connection is kept, which bounds a slow one as well.
const CONNECTION: Duration = Duration::from_secs(60);
const CONNECTIONS: usize = 32;
/// The longest name a passkey is given.
const MAX_NAME: usize = 60;

const TOKEN: &str = "x-vault-token";
/// What is being added, as base64url of its JSON, beside its value.
const ENTRY: &str = "x-vault-entry";
/// Crockford's: none of I, L, O and U.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// One thing a passkey is asked to sign for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    /// Show the listing, for a while.
    Open,
    /// `shown` and `definition` are what the owner had in front of them.
    Approve {
        handle: Handle,
        shown: Digest,
        definition: Option<Digest>,
    },
    Remove {
        handle: Handle,
        shown: Digest,
    },
    /// With its password, when one is stored.
    DropSite {
        name: String,
        shown: Digest,
        password: Option<Digest>,
    },
    /// Open the site in the live view, as it was shown.
    View {
        name: String,
        shown: Digest,
    },
    /// Open it in a window, of about this size, for the owner to sign in to.
    SignIn {
        name: String,
        shown: Digest,
        width: u16,
        height: u16,
    },
    /// A code for another device.
    Invite,
    Forget {
        id: String,
    },
}

impl Act {
    fn digest(&self) -> Result<Digest, Refused> {
        let text = serde_json::to_vec(self).map_err(|e| Refused::new(500, e.to_string()))?;
        Ok(Digest::of(&text))
    }
}

/// A site and the password that signs in to it, as one thing to sign.
/// `was_*` is what was shown under that name, which this replaces.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    site: Site,
    was_site: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    entry: Option<NewEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    remove_allowed: Vec<usize>,
    was_entry: Option<Digest>,
}

impl Setup {
    // The form carries only positions. Even an old form keeps every grant.
    fn keep_allowed(&mut self, store: &Store) -> Result<(), Refused> {
        if !self.site.allowed.is_empty() {
            return Err(Refused::new(
                400,
                "only a request from the site can add a kind",
            ));
        }
        let old = store
            .sites()?
            .into_iter()
            .find(|s| s.name == self.site.name);
        if let Some(site) = old {
            if self.was_site != Some(site.digest()) {
                return Err(Refused::new(409, "the site is not as it was shown"));
            }
            for (i, kind) in site.allowed.into_iter().enumerate() {
                if !self.remove_allowed.contains(&i) {
                    self.site.allowed.push(kind);
                }
            }
        }
        Ok(())
    }

    /// What can be said to be wrong before a passkey is asked for.
    fn check(&self, definitions: &Definitions, typed: bool) -> Result<(), Refused> {
        let bad = |why: String| Err(Refused::new(400, why));
        self.site
            .check()
            .map_err(|e| Refused::new(400, e.to_string()))?;
        let Some(entry) = &self.entry else {
            if typed || self.site.login.is_none() {
                return bad("give a password or set up sign-in by email".into());
            }
            return Ok(());
        };
        if self.site.login.is_some() {
            return bad("a password entry already names the login".into());
        }
        if self.site.emailed.is_some()
            && !crate::enrolled::address(entry.username.as_deref().unwrap_or(&self.site.account))
        {
            return bad("the login must be an email address".into());
        }
        if let Err(why) = entry.check() {
            return bad(why.to_string());
        }
        let handle = self.site.signs_in_with();
        if handle.is_err() || handle.ok().as_ref() != Some(&entry.handle) {
            return bad("that password is not this site's".into());
        }
        let opens = |o: &crate::entry::Origin| self.site.may_open(o.host());
        if let Some(origin) = entry.origins.iter().find(|o| !opens(o)) {
            return bad(format!("{origin} is not one of the site's own addresses"));
        }
        if !typed && self.was_entry.is_none() {
            return bad("type the password".into());
        }
        match definitions.of(&entry.handle) {
            Ok(None) => Ok(()),
            Ok(Some(_)) => bad("a vendor's definition has that name; choose another".into()),
            Err(unreadable) => bad(unreadable.to_string()),
        }
    }

    fn says(&self) -> String {
        let mut says = words::describe_site(&self.site);
        let Some(entry) = &self.entry else {
            if self.was_entry.is_some() {
                says += "  The stored password will be removed.\n";
            }
            return says;
        };
        // What is typed as the login, which is not always what the site
        // then shows. Quoted, so that it draws no row of its own.
        if let Some(login) = &entry.username {
            says += &format!("  {:<12}{login:?}\n", "login");
        }
        for origin in &entry.origins {
            says += &format!("  {:<12}{origin}, and nowhere else\n", "types it at");
        }
        says
    }
}

#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Permission {
    Send,
    Allow,
}

enum Asking {
    Request {
        permission: Permission,
        shown: Digest,
        question: String,
    },
    /// The value waits here, and is wiped with the question.
    Setup(Box<Setup>, Option<Secret>),
    /// Enrolling, with the invitation it was asked under.
    Enrol {
        name: String,
        invitation: Digest,
    },
    Act(Act),
}

impl Asking {
    fn page(&self, vault: &Page) -> Page {
        match self {
            Self::Request {
                permission: Permission::Send | Permission::Allow,
                ..
            } => Page::parse(&format!("https://{}", vault.host())).expect("the vault's host"),
            _ => vault.clone(),
        }
    }

    /// Whether anyone at all could have asked it.
    fn by_anyone(&self) -> bool {
        matches!(self, Asking::Act(Act::Open))
    }
}

struct Asked {
    challenge: Challenge,
    asking: Asking,
    until: Instant,
}

struct Invitation {
    code: Digest,
    until: Instant,
    tries: u32,
}

#[derive(Default)]
struct Held {
    invitation: Option<Invitation>,
    asked: Vec<Asked>,
    /// Digests of the tokens given out.
    open: Vec<(Digest, Instant)>,
}

/// Where the page is, and what it has asked and given out. All of it is in
/// memory, so a restart ends every invitation and every open listing.
pub struct Door {
    page: Page,
    port: u16,
    held: Mutex<Held>,
    now: fn() -> Instant,
    live: live::Lives,
    opener: Option<live::Opener>,
    windows: Option<live::Windows>,
    pub(crate) forgetter: Option<live::Forgetter>,
    /// Whether it has its port, so that no one is sent to a page that is
    /// not there.
    listening: std::sync::atomic::AtomicBool,
}

/// Why a request to the page was not done.
#[derive(Debug)]
struct Refused {
    status: u16,
    why: String,
}

impl Refused {
    fn new(status: u16, why: impl Into<String>) -> Refused {
        Refused {
            status,
            why: why.into(),
        }
    }
}

impl From<Refusal> for Refused {
    fn from(refusal: Refusal) -> Refused {
        Refused::new(409, refusal.to_string())
    }
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut out = [0; N];
    SystemRandom::new()
        .fill(&mut out)
        .map_err(|_| "the system gave no random bytes".to_string())?;
    Ok(out)
}

/// A code as it is compared: a person may type it in small letters, with
/// or without its dash, and take a 0 for an O.
fn code_digest(code: &str) -> Digest {
    let plain: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    Digest::of(plain.as_bytes())
}

/// A name nobody can guess, for one thing that is asked about later.
pub(crate) fn a_token() -> Result<String, String> {
    random::<32>().map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
}

impl Door {
    /// The page at `origin`, listening on the same port of loopback. The
    /// port is always stated: 443 is where the web app is, and a page
    /// with no port would be on its origin (§3).
    pub fn at(origin: &str) -> Result<Door, Invalid> {
        let page = Page::parse(origin)?;
        let port = origin
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse().ok())
            .ok_or_else(|| {
                Invalid(format!(
                    "{origin:?} names no port: the vault's page has one of its own"
                ))
            })?;
        Ok(Door {
            page,
            port,
            held: Mutex::default(),
            now: Instant::now,
            live: live::Lives::default(),
            opener: None,
            windows: None,
            forgetter: None,
            listening: false.into(),
        })
    }

    /// How a site's browser is started here. Without it none is opened.
    pub fn opening(mut self, opener: live::Opener) -> Door {
        self.opener = Some(opener);
        self
    }

    /// With what opens a window for the owner to sign in to.
    pub fn showing(mut self, windows: live::Windows) -> Door {
        self.windows = Some(windows);
        self
    }

    /// How what a site's browser kept is deleted here.
    pub fn forgetting(mut self, forgetter: live::Forgetter) -> Door {
        self.forgetter = Some(forgetter);
        self
    }

    pub(crate) fn opener(&self) -> Option<live::Opener> {
        self.opener.clone()
    }

    pub fn origin(&self) -> &str {
        self.page.origin()
    }

    /// Its address, once it can be opened.
    pub fn address(&self) -> Option<&str> {
        let up = self.listening.load(Ordering::Relaxed);
        up.then(|| self.origin())
    }

    pub async fn listen(&self) -> std::io::Result<TcpListener> {
        let listener = TcpListener::bind(("127.0.0.1", self.port)).await?;
        self.listening.store(true, Ordering::Relaxed);
        Ok(listener)
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new code, in place of any before it. Whoever asks has proven to
    /// be the owner: by `sudo`, or by a passkey already enrolled.
    pub(crate) fn invite(&self) -> Result<String, String> {
        let bytes: [u8; 10] = random()?;
        let mut code: String = bytes
            .iter()
            .map(|b| LETTERS[usize::from(b % 32)] as char)
            .collect();
        self.held().invitation = Some(Invitation {
            code: code_digest(&code),
            until: (self.now)() + INVITED,
            tries: 0,
        });
        code.insert(5, '-');
        Ok(code)
    }

    fn ask(&self, asking: Asking, act: &Digest) -> Result<Value, Refused> {
        let once = random().map_err(|why| Refused::new(500, why))?;
        let challenge = Challenge::of(&once, act);
        let now = (self.now)();
        let mut held = self.held();
        held.asked.retain(|a| a.until > now);
        let alike = |a: &Asked| a.asking.by_anyone() == asking.by_anyone();
        if held.asked.iter().filter(|a| alike(a)).count() >= HELD {
            if let Some(oldest) = held.asked.iter().position(alike) {
                held.asked.remove(oldest);
            }
        }
        held.asked.push(Asked {
            challenge,
            asking,
            until: now + ASKED,
        });
        Ok(json!({ "challenge": challenge.text(), "host": self.page.host() }))
    }

    /// What was asked under this challenge. It is taken: whatever comes of
    /// the answer, the challenge is not good again.
    fn answered(&self, challenge: &str) -> Result<Asked, Refused> {
        let now = (self.now)();
        let mut held = self.held();
        held.asked.retain(|a| a.until > now);
        let at = held
            .asked
            .iter()
            .position(|a| a.challenge.text() == challenge)
            .ok_or_else(|| Refused::new(403, "that took too long, or was used; start again"))?;
        Ok(held.asked.remove(at))
    }

    pub(crate) fn offer(
        &self,
        permission: Permission,
        shown: Digest,
        question: &str,
    ) -> Result<Value, String> {
        let record = serde_json::to_vec(&("mecha-vault permission v1", permission, shown))
            .expect("permission");
        self.ask(
            Asking::Request {
                permission,
                shown,
                question: question.into(),
            },
            &Digest::of(&record),
        )
        .map_err(|e| e.why)
    }

    pub(crate) fn withdraw(&self, id: &str) {
        self.held()
            .asked
            .retain(|a| !matches!(&a.asking,Asking::Request{question,..} if question==id));
    }

    pub(crate) fn permission(
        &self,
        store: &Store,
        answer: &Finish,
        current: Digest,
    ) -> Result<Permission, String> {
        let asked = self.answered(&answer.challenge).map_err(|e| e.why)?;
        let Asking::Request {
            permission, shown, ..
        } = &asked.asking
        else {
            return Err("that was for another act".into());
        };
        if *shown != current {
            return Err("the request changed".into());
        }
        self.signed(store, answer, &asked).map_err(|e| e.why)?;
        Ok(*permission)
    }

    fn enrol_begin(&self, code: &str, name: &str) -> Result<Value, Refused> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.contains(char::is_control) {
            return Err(Refused::new(400, "give this device a short name"));
        }
        let given = code_digest(code);
        let now = (self.now)();
        {
            let mut held = self.held();
            let refused = || Refused::new(403, "that code is not good, or no longer");
            let invitation = held.invitation.as_mut().ok_or_else(refused)?;
            if invitation.until <= now {
                held.invitation = None;
                return Err(refused());
            }
            if invitation.code != given {
                invitation.tries += 1;
                if invitation.tries >= TRIES {
                    held.invitation = None;
                }
                return Err(refused());
            }
        }
        let asking = Asking::Enrol {
            name: name.into(),
            invitation: given,
        };
        self.ask(asking, &given)
    }

    fn enrol_finish(&self, service: &Service, answer: EnrolFinish) -> Result<Value, Refused> {
        let asked = self.answered(&answer.challenge)?;
        let Asking::Enrol { name, invitation } = asked.asking else {
            return Err(Refused::new(403, "that challenge was not for an enrolment"));
        };
        let key = enrolled(&answer.enrolment, &self.page, &asked.challenge)
            .map_err(|why| Refused::new(403, why.to_string()))?;
        // The code is spent here, on a key that was made, so a prompt the
        // owner dismissed can be tried again.
        let spent = {
            let mut held = self.held();
            let now = (self.now)();
            held.invitation
                .take_if(|i| i.code == invitation)
                .is_some_and(|i| i.until > now)
        };
        if !spent {
            return Err(Refused::new(403, "that code is not good, or no longer"));
        }
        service.with_store(|store, _, at| store.enrol(Enrolled { key, name, at }))?;
        Ok(json!({ "enrolled": true }))
    }

    fn is_open(&self, token: Option<&HeaderValue>) -> Result<(), Refused> {
        let now = (self.now)();
        let mut held = self.held();
        held.open.retain(|(_, until)| *until > now);
        let given = token.map(|t| Digest::of(t.as_bytes()));
        match given {
            Some(given) if held.open.iter().any(|(t, _)| *t == given) => Ok(()),
            _ => Err(Refused::new(401, "open the vault with your passkey first")),
        }
    }

    async fn finish(&self, service: &Service, answer: Finish) -> Result<Value, Refused> {
        let asked = self.answered(&answer.challenge)?;
        let (mut dropped, mut new) = (None, None);
        match &asked.asking {
            Asking::Act(Act::DropSite { name, .. }) => dropped = Some(name.clone()),
            Asking::Setup(setup, _) if setup.was_site.is_none() => {
                new = Some(setup.site.name.clone());
            }
            _ => {}
        }
        // A site that is new starts with nothing, also when one of its name
        // was removed and its profile could not be deleted then. Asked of
        // the list, since what is on it is not to be touched.
        if let Some(name) = new {
            // The passkey first: nothing is deleted on a request nobody
            // signed. It is looked up again below, with the act.
            let listed = service.with_store(|store, _, _| {
                self.signed(store, &answer, &asked)?;
                Ok::<_, Refused>(store.sites()?)
            })?;
            if !listed.iter().any(|s| s.name == name) {
                if let Err(why) = self.forget_site(service, name.clone()).await {
                    let why = format!(
                        "an earlier site was named {name}, and what its browser kept could not be deleted: {why}"
                    );
                    return Err(Refused::new(409, why));
                }
            }
        }
        let mut said = self.finish_asked(service, answer, asked)?;
        if let Some(name) = dropped {
            if let Err(why) = self.forget_site(service, name).await {
                eprintln!("mecha-vault: a removed site's browser data was not deleted: {why}");
                said["left"] = why.into();
            }
        }
        Ok(said)
    }

    fn signed(&self, store: &Store, answer: &Finish, asked: &Asked) -> Result<(), Refused> {
        let keys: Vec<_> = store.passkeys()?.into_iter().map(|k| k.key).collect();
        proven(
            &answer.signed,
            &asked.asking.page(&self.page),
            &asked.challenge,
            &keys,
        )
        .map(|_| ())
        .map_err(|why| Refused::new(403, why.to_string()))
    }

    async fn forget_site(&self, service: &Service, name: String) -> Result<(), String> {
        let Some(forgetter) = self.forgetter.clone() else {
            return Ok(());
        };
        // In a task of its own: a page closed meanwhile stops nothing.
        let (lives, signings) = (self.live.clone(), service.signings.clone());
        let gone = tokio::spawn(async move { lives.forget(name, forgetter, signings).await });
        match gone.await {
            Ok(done) => done.map_err(|e| format!("{e:#}")),
            Err(_) => Err("deleting it stopped".into()),
        }
    }

    fn finish_asked(
        &self,
        service: &Service,
        answer: Finish,
        asked: Asked,
    ) -> Result<Value, Refused> {
        if let Asking::Enrol { .. } = asked.asking {
            return Err(Refused::new(403, "that challenge was for an enrolment"));
        }
        let refused = |why: String| Refused::new(403, why);
        // The key is looked up and the act done under one hold of the
        // store, so a passkey forgotten meanwhile does nothing more.
        service.with_store(|store, definitions, now| {
            self.signed(store, &answer, &asked)?;
            match asked.asking {
                Asking::Act(act) => {
                    self.done(act, store, definitions, now, service.signings.clone())
                }
                Asking::Setup(setup, secret) => set_up(*setup, secret, store, definitions, now),
                Asking::Request { .. } => Err(refused("that was for a site request".into())),
                Asking::Enrol { .. } => Err(refused("that was for an enrolment".into())),
            }
        })
    }

    fn done(
        &self,
        act: Act,
        store: &Store,
        definitions: &Definitions,
        now: u64,
        signings: crate::signing::Signings,
    ) -> Result<Value, Refused> {
        match act {
            Act::Open => {
                let token: [u8; 32] = random().map_err(|why| Refused::new(500, why))?;
                let token = URL_SAFE_NO_PAD.encode(token);
                let mut held = self.held();
                if held.open.len() >= HELD {
                    held.open.remove(0);
                }
                held.open
                    .push((Digest::of(token.as_bytes()), (self.now)() + OPEN));
                Ok(json!({ "token": token, "seconds": OPEN.as_secs() }))
            }
            Act::Approve {
                handle,
                shown,
                definition,
            } => match approve(
                store,
                definitions,
                &handle,
                &shown,
                definition.as_ref(),
                now,
            ) {
                Answer::Approved { .. } => Ok(json!({ "done": "approved" })),
                Answer::Refused { message, .. } => Err(Refused::new(409, message)),
                _ => Err(Refused::new(500, "the vault answered out of turn")),
            },
            Act::Remove { handle, shown } => {
                if store.get(&handle)?.entry.binding() != shown {
                    return Err(Refused::new(
                        409,
                        format!("the entry {handle} is not the one that was shown"),
                    ));
                }
                store.remove(&handle)?;
                Ok(json!({ "done": "removed" }))
            }
            Act::DropSite {
                name,
                shown,
                password,
            } => {
                let handle = Handle::new(&name, Kind::Password).map_err(Refusal::from)?;
                let there = match store.get(&handle) {
                    Ok(listed) => Some(listed.entry.binding()),
                    Err(Refusal::NoSuchEntry(_)) => None,
                    Err(e) => return Err(e.into()),
                };
                if there != password {
                    let why = format!("the entry {handle} is not the one that was shown");
                    return Err(Refused::new(409, why));
                }
                store.drop_site(&name, &shown)?;
                if there.is_some() {
                    store.remove(&handle)?;
                }
                Ok(json!({ "done": "dropped" }))
            }
            Act::View { .. } | Act::SignIn { .. } => {
                let (name, shown, size) = match act {
                    Act::View { name, shown } => (name, shown, None),
                    Act::SignIn {
                        name,
                        shown,
                        width,
                        height,
                    } => (name, shown, Some((width, height))),
                    _ => unreachable!("one of the two"),
                };
                let site = store.sites()?.into_iter().find(|s| s.name == name);
                let site = site.filter(|s| s.digest() == shown).ok_or_else(|| {
                    Refused::new(409, format!("the site {name} is not as it was shown"))
                })?;
                let opener = self.opener.clone().ok_or_else(|| {
                    Refused::new(
                        409,
                        "the vault has no browser here; run its installer with --site",
                    )
                })?;
                match (size, self.windows.clone()) {
                    (None, _) => self.live.open(site, opener, signings),
                    (Some(size), Some(windows)) => {
                        let lives = &self.live;
                        lives.open_window(site, size, windows, opener, signings)
                    }
                    (Some(_), None) => Err(Refused::new(409, "the vault has no such window here")),
                }
            }
            Act::Invite => {
                let code = self.invite().map_err(|why| Refused::new(500, why))?;
                Ok(json!({ "code": code }))
            }
            Act::Forget { id } => {
                store.forget(&id)?;
                // It may be the one that opened a listing somewhere.
                self.held().open.clear();
                self.live.end_all();
                Ok(json!({ "done": "forgotten" }))
            }
        }
    }
}

/// Does what one signature said: the password first, approved, and then the
/// site that signs in with it. A stop between the two leaves a password no
/// site uses, which the page shows as one to finish.
fn set_up(
    setup: Setup,
    secret: Option<Secret>,
    store: &Store,
    definitions: &Definitions,
    now: u64,
) -> Result<Value, Refused> {
    setup.check(definitions, secret.is_some())?;
    let name = setup.site.name.clone();
    let sites = store.sites()?;
    if setup.was_site.is_none() && sites.len() >= MAX_SITES {
        let why = format!("the vault holds {MAX_SITES} sites and no more");
        return Err(Refused::new(409, why));
    }
    let there = sites.into_iter().find(|s| s.name == name);
    if there.map(|s| s.digest()) != setup.was_site {
        let why = format!("the site {name} is not as it was shown; look at it again");
        return Err(Refused::new(409, why));
    }
    let mut unused = None;
    if let Some(entry) = setup.entry {
        let entry = store.settle(entry, secret, setup.was_entry.as_ref(), now)?;
        let approved = crate::service::approved_for(definitions, &entry.handle)?;
        store.approve(&entry.handle, &approved, now)?;
    } else {
        let handle = setup.site.signs_in_with().map_err(Refusal::from)?;
        let there = match store.get(&handle) {
            Ok(listed) => Some(listed.entry.binding()),
            Err(Refusal::NoSuchEntry(_)) => None,
            Err(e) => return Err(e.into()),
        };
        if there != setup.was_entry {
            return Err(Refused::new(409, "the stored password has changed"));
        }
        unused = there.map(|_| handle);
    }
    store.enrol_site(setup.site, setup.was_site.as_ref())?;
    // Last: a password left behind is not used, and one lost is lost for good.
    if let Some(handle) = unused {
        store.remove(&handle)?;
    }
    Ok(json!({ "done": "set up" }))
}

/// A value that came as the whole of a request. The vault's own copy is
/// wiped when it goes. The request's is wiped too, where nothing else
/// holds it.
fn value_of(body: Bytes) -> Result<Secret, Invalid> {
    let secret = Secret::new(body.to_vec());
    if let Ok(mut body) = body.try_into_mut() {
        body.zeroize();
    }
    secret
}

/// Everything the page shows, in the words the terminal uses.
fn listing(store: &Store, definitions: &Definitions) -> Result<Value, Refused> {
    let listing = store.list()?;
    let mut unreadable: Vec<String> = listing.unreadable.iter().map(|u| u.to_string()).collect();
    let mut entries = Vec::new();
    for listed in &listing.entries {
        let handle = &listed.entry.handle;
        let mut says = words::describe(listed);
        let mut definition = None;
        // Why it cannot be approved as it stands, if it cannot.
        let mut cannot = None;
        match definitions.of(handle) {
            Ok(None) => {}
            Ok(Some(found)) => {
                says += &words::describe_definition(found);
                definition = Some(found.digest());
                if !found.describes(&listed.entry) {
                    cannot = Some("it is not the entry its vendor's definition describes".into());
                }
            }
            Err(why) => cannot = Some(format!("its vendor's definition is not usable: {why}")),
        }
        let current = definition.unwrap_or_else(crate::service::listed_only);
        entries.push(json!({
            "handle": handle,
            "says": says,
            "account": listed.entry.username,
            "origins": listed.entry.origins,
            "shown": listed.entry.binding(),
            "definition": definition,
            "cannot": cannot,
            "approved": store.usable(handle, &current).is_ok(),
        }));
    }
    let keys = store.passkeys()?;
    let keys: Vec<_> = keys
        .iter()
        .map(|k| json!({ "id": k.key.id, "name": k.name, "at": words::date(k.at) }))
        .collect();
    unreadable.sort();
    // The entries are still shown: they are not what is wrong. It is said
    // where the sites would be, and never as there being none.
    let (sites, sites_unreadable) = match store.sites() {
        Ok(sites) => (sites, None),
        Err(why) => (Vec::new(), Some(why.to_string())),
    };
    let sites: Vec<_> = sites
        .iter()
        .map(|s| json!({ "site": s, "kinds": s.allowed.iter().map(|k|k.words()).collect::<Vec<_>>(), "says": words::describe_site(s), "shown": s.digest() }))
        .collect();
    Ok(
        json!({ "entries": entries, "sites": sites, "sites_unreadable": sites_unreadable, "unreadable": unreadable, "passkeys": keys }),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    address: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnrolBegin {
    code: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnrolFinish {
    challenge: String,
    enrolment: Enrolment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    challenge: String,
    signed: Signed,
}

fn read<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Refused> {
    serde_json::from_slice(body).map_err(|_| Refused::new(400, "that request cannot be read"))
}

/// The same, with what was wrong: it is the owner's own form, read back.
fn read_said<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Refused> {
    serde_json::from_slice(body).map_err(|e| Refused::new(400, e.to_string()))
}

const HTML: &str = include_str!("page/index.html");
const SCRIPT: &str = include_str!("page/page.js");
const STYLE: &str = include_str!("page/page.css");
const ICON: &str = include_str!("page/favicon.svg");
/// The web app's typefaces (OFL, beside them), so nothing is fetched from
/// anywhere else to look like it.
const FONTS: [(&str, &[u8]); 3] = [
    (
        "/inter-400.woff2",
        include_bytes!("page/fonts/inter-400.woff2"),
    ),
    (
        "/inter-600.woff2",
        include_bytes!("page/fonts/inter-600.woff2"),
    ),
    (
        "/mono-400.woff2",
        include_bytes!("page/fonts/mono-400.woff2"),
    ),
];

type Out = Response<Full<Bytes>>;

/// Every answer goes out through here, so every one carries the same
/// rules: the page's own files and nothing inline, never in a frame, never
/// kept.
fn out(status: u16, kind: &'static str, body: impl Into<Bytes>) -> Out {
    let mut response = Response::new(Full::new(body.into()));
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
    let headers = response.headers_mut();
    for (name, value) in [
        ("content-type", kind),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
             font-src 'self'; img-src 'self'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cache-control", "no-store"),
    ] {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    response
}

impl Door {
    /// Whether a request is one the page itself would send. The host is
    /// looked at so that another name pointed at this port is not the
    /// page, and the origin so that another page's script does not write.
    fn sent_by_the_page(&self, request: &Request<Incoming>) -> Result<(), Refused> {
        let headers = request.headers();
        // Said once: of two, which one counts is not left to a guess.
        let is = |name, value: &str| {
            let mut said = headers.get_all(name).iter();
            said.next().is_some_and(|v| v == value) && said.next().is_none()
        };
        let host = self.origin().trim_start_matches("https://");
        if !is(HOST, host) {
            return Err(Refused::new(421, "this is not the vault's address"));
        }
        // Neither kind is one a plain form can send.
        let kind = match request.uri().path() {
            "/api/setup" | "/api/view/type" => "application/octet-stream",
            _ => "application/json",
        };
        if request.method() == Method::POST
            && !(is(ORIGIN, self.origin()) && is(CONTENT_TYPE, kind))
        {
            return Err(Refused::new(403, "that did not come from the vault's page"));
        }
        Ok(())
    }

    async fn route(&self, service: &Service, request: Request<Incoming>) -> Result<Out, Refused> {
        self.sent_by_the_page(&request)?;
        let method = request.method().clone();
        let path = request.uri().path().to_string();
        let token = request.headers().get(TOKEN).cloned();
        let entry = request.headers().get(ENTRY).cloned();
        // Before the value is read: one nobody may add is not taken in.
        if path == "/api/setup" {
            self.is_open(token.as_ref())?;
        }
        if method == Method::GET {
            return match path.as_str() {
                "/" => Ok(out(200, "text/html; charset=utf-8", HTML)),
                "/page.js" => Ok(out(200, "text/javascript; charset=utf-8", SCRIPT)),
                "/page.css" => Ok(out(200, "text/css; charset=utf-8", STYLE)),
                "/favicon.svg" => Ok(out(200, "image/svg+xml", ICON)),
                path => match FONTS.iter().find(|(name, _)| *name == path) {
                    Some((_, font)) => Ok(out(200, "font/woff2", *font)),
                    None => Err(Refused::new(404, "there is nothing here")),
                },
            };
        }
        if method != Method::POST {
            return Err(Refused::new(405, "there is nothing here"));
        }
        let body = Limited::new(request.into_body(), MAX_BODY)
            .collect()
            .await
            .map_err(|_| Refused::new(413, "that request cannot be read"))?
            .to_bytes();
        let said = match path.as_str() {
            "/api/enrol/begin" => {
                let asked: EnrolBegin = read(&body)?;
                self.enrol_begin(&asked.code, &asked.name)?
            }
            "/api/enrol/finish" => self.enrol_finish(service, read(&body)?)?,
            "/api/begin" => {
                let act: Act = read_said(&body)?;
                // Opening is the one act that can be asked for unopened.
                if act != Act::Open {
                    self.is_open(token.as_ref())?;
                }
                let digest = act.digest()?;
                self.ask(Asking::Act(act), &digest)?
            }
            "/api/finish" => self.finish(service, read(&body)?).await?,
            "/api/setup" => {
                let typed = !body.is_empty();
                let secret = typed.then(|| value_of(body)).transpose();
                let setup = entry
                    .and_then(|e| URL_SAFE_NO_PAD.decode(e).ok())
                    .ok_or_else(|| Refused::new(400, "that request cannot be read"))?;
                let mut setup: Setup = read_said(&setup)?;
                service.with_store(|store, definitions, _| {
                    setup.keep_allowed(store)?;
                    setup.check(definitions, typed)
                })?;
                let secret = secret.map_err(|e| Refused::new(400, e.to_string()))?;
                let said = serde_json::to_vec(&(&setup, typed))
                    .map_err(|e| Refused::new(500, e.to_string()))?;
                let says = setup.says();
                let mut asked =
                    self.ask(Asking::Setup(Box::new(setup), secret), &Digest::of(&said))?;
                asked["says"] = says.into();
                asked
            }
            "/api/find" => {
                self.is_open(token.as_ref())?;
                let asked: Find = read(&body)?;
                self.live.find(&asked.address, self.opener.clone()).await?
            }
            "/api/listing" => {
                self.is_open(token.as_ref())?;
                service.with_store(|store, definitions, _| listing(store, definitions))?
            }
            "/api/view/look" => {
                let view = self.live.is(token.as_ref())?;
                self.live.look(&view, read(&body)?).await?
            }
            "/api/view/act" => {
                let view = self.live.is(token.as_ref())?;
                self.live.act(&view, read(&body)?).await?
            }
            "/api/view/type" => {
                let view = self.live.is(token.as_ref())?;
                self.live.type_text(&view, body).await?
            }
            "/api/view/fill" => {
                let view = self.live.is(token.as_ref())?;
                self.live.fill(&view, service).await?
            }
            "/api/view/check" => {
                let view = self.live.is(token.as_ref())?;
                self.live.check(&view, service.signings.clone()).await?
            }
            "/api/view/close" => {
                let view = self.live.is(token.as_ref())?;
                self.live.stop(&view).await?
            }
            _ => return Err(Refused::new(404, "there is nothing here")),
        };
        Ok(out(200, "application/json", said.to_string()))
    }
}

/// Answers the page until the process ends.
pub async fn serve(listener: TcpListener, door: Arc<Door>, service: Arc<Service>) {
    let room = Arc::new(tokio::sync::Semaphore::new(CONNECTIONS));
    // A question nobody answered is dropped with the password it holds.
    let asked = Arc::downgrade(&door);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(SWEPT).await;
            let Some(door) = asked.upgrade() else { return };
            let now = (door.now)();
            door.held().asked.retain(|a| a.until > now);
        }
    });
    loop {
        let Ok(place) = room.clone().acquire_owned().await else {
            return;
        };
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(_) => {
                // Out of descriptors, most likely: not a loop to spin in.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let (door, service) = (door.clone(), service.clone());
        tokio::spawn(async move {
            let _place = place;
            let answer = hyper::service::service_fn(move |request| {
                let (door, service) = (door.clone(), service.clone());
                async move {
                    let response = match door.route(&service, request).await {
                        Ok(response) => response,
                        Err(refused) => out(
                            refused.status,
                            "application/json",
                            json!({ "error": refused.why }).to_string(),
                        ),
                    };
                    Ok::<_, Infallible>(response)
                }
            });
            let talk = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                // One request each, so none is cut off by the limit on a
                // connection that was open before it.
                .keep_alive(false)
                .header_read_timeout(Duration::from_secs(10))
                .serve_connection(TokioIo::new(stream), answer);
            let _ = tokio::time::timeout(CONNECTION, talk).await;
        });
    }
}

#[cfg(test)]
mod tests;
