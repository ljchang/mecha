//! The live view as the page serves it: one at a time, opened by a passkey
//! over the site as it was shown, and driven with a token of its own.
//!
//! It closes by itself: when the site shows the enrolled account, when its
//! time is up, or when nobody has looked for a while. Each way the browser
//! is closed and not killed, since that is when what it is signed in to is
//! written out.

use super::{random, Refused, URL_SAFE_NO_PAD};
use crate::enrolled::Site;
use crate::entry::Digest;
use crate::service::Service;
use crate::site::view::{Hand, View, Visit};
use crate::HostPattern;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hyper::body::Bytes;
use hyper::header::HeaderValue;
use serde::Deserialize;
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use zeroize::{Zeroize, Zeroizing};

/// The longest one view is open.
const LONGEST: Duration = Duration::from_secs(15 * 60);
/// How long it stays open with nobody looking: a phone that was put away.
const UNSEEN: Duration = Duration::from_secs(90);
/// How long a look waits for the page to change, and how often it looks. A
/// picture takes some thirty milliseconds.
const WAITS: Duration = Duration::from_millis(1500);
const BETWEEN: Duration = Duration::from_millis(40);
/// How long a look at a site to be set up goes on, inside what one request
/// may take (`CONNECTION`) with a browser's start and end.
const FINDS: Duration = Duration::from_secs(25);

type Opening = Pin<Box<dyn Future<Output = anyhow::Result<View>> + Send>>;
/// Starts a site's browser, as this system does it.
pub type Opener = Arc<dyn Fn(Visit) -> Opening + Send + Sync>;

type Forgetting = Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>>;
/// Deletes what a site's browser kept, given the site's name.
pub type Forgetter = Arc<dyn Fn(String) -> Forgetting + Send + Sync>;
/// How long a browser that was closed has to let its profile go.
const LETS_GO: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });

enum State {
    Starting,
    Open(Arc<View>),
    /// Over, and why, for the device that had it.
    Closed(String),
}

struct Live {
    site: Site,
    token: Digest,
    state: State,
    until: Instant,
    seen: Instant,
}

/// The view there is, if there is one.
#[derive(Default, Clone)]
pub(super) struct Lives {
    live: Arc<Mutex<Option<Live>>>,
    /// Held from before a browser starts until it is up, or gone again:
    /// two never want one site's profile at once.
    starting: Arc<tokio::sync::Mutex<()>>,
    finding: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Looking {
    width: u32,
    height: u32,
    /// What the page has. The answer waits a moment for something else.
    seen: Option<Digest>,
}

fn trouble(e: anyhow::Error) -> Refused {
    Refused::new(409, format!("{e:#}"))
}

impl Lives {
    fn held(&self) -> std::sync::MutexGuard<'_, Option<Live>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Opens `site`, in place of a view already open. What a passkey was
    /// checked for is the caller's to have settled.
    pub(super) fn open(
        &self,
        site: Site,
        opener: Opener,
        signings: crate::signing::Signings,
    ) -> Result<Value, Refused> {
        let token: [u8; 32] = random().map_err(|why| Refused::new(500, why))?;
        let token = URL_SAFE_NO_PAD.encode(token);
        let given = Digest::of(token.as_bytes());
        let now = Instant::now();
        let before = self.held().replace(Live {
            token: given,
            site: site.clone(),
            state: State::Starting,
            until: now + LONGEST,
            seen: now,
        });
        let lives = self.clone();
        tokio::spawn(async move {
            let turn = lives.starting.clone().lock_owned().await;
            // The one before may be this same site, whose profile one
            // browser holds at a time.
            if let Some(State::Open(view)) = before.map(|l| l.state) {
                let _ = view.end().await;
            }
            let ours = |l: &Live| l.token == given && matches!(l.state, State::Starting);
            if !lives.held().as_ref().is_some_and(ours) {
                // Over before it began: the site may have been removed, and
                // a browser would make it a profile again.
                return;
            }
            signings.give_way(&site.name).await;
            match opener(Visit::of(&site)).await {
                Ok(view) => lives.watch(given, Arc::new(view), turn).await,
                Err(e) => drop(lives.over(&given, format!("The site did not open: {e:#}"))),
            }
        });
        Ok(json!({ "view": token }))
    }

    /// Looks at the site at `address` in a browser that holds nothing, and
    /// says what setting it up would take. It opens nothing of the owner's,
    /// so an open vault is enough to ask.
    pub(super) async fn find(
        &self,
        address: &str,
        opener: Option<Opener>,
    ) -> Result<Value, Refused> {
        let bad = |why: &str| Refused::new(400, why);
        let opener = opener.ok_or_else(|| {
            Refused::new(
                409,
                "the vault has no browser here; run its installer with --site",
            )
        })?;
        let url = reqwest::Url::parse(address).map_err(|_| bad("that is not an address"))?;
        let host = url.host_str().unwrap_or_default().to_string();
        if url.scheme() != "https" || url.port().is_some() || HostPattern::parse(&host).is_err() {
            return Err(bad(
                "the address has to be a site's, starting with https://",
            ));
        }
        let start = format!("https://{host}{}", url.path());
        let Ok(one) = self.finding.clone().try_lock_owned() else {
            return Err(Refused::new(409, "another site is being looked at"));
        };
        let (visit, seen) = Visit::looking(&start);
        // In a task of its own, so that a page closed meanwhile leaves no
        // browser half way.
        let looking = tokio::spawn(async move {
            let _one = one;
            let view = opener(visit).await?;
            let at = tokio::time::timeout(FINDS, view.find_sign_in()).await;
            let _ = view.end().await;
            anyhow::Ok(at.unwrap_or(Ok(None))?)
        });
        let at = looking
            .await
            .map_err(|_| Refused::new(500, "the look at the site stopped"))?
            .map_err(trouble)?;
        let seen = seen.lock().unwrap_or_else(|e| e.into_inner());
        if seen.pages.is_empty() {
            return Err(Refused::new(409, "nothing opened at that address"));
        }
        Ok(json!(crate::site::find::propose(&host, at, &seen)))
    }

    /// Puts the view up, and takes it down when its time comes.
    async fn watch(&self, token: Digest, view: Arc<View>, turn: tokio::sync::OwnedMutexGuard<()>) {
        let ours = {
            let mut held = self.held();
            match held.as_mut().filter(|l| l.token == token) {
                Some(live) if matches!(live.state, State::Starting) => {
                    live.state = State::Open(view.clone());
                    live.seen = Instant::now();
                    true
                }
                // Closed, or replaced, while it was starting.
                _ => false,
            }
        };
        if !ours {
            let _ = view.end().await;
            return;
        }
        drop(turn);
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let now = Instant::now();
            let why = match self.held().as_ref().filter(|l| l.token == token) {
                Some(live) if !matches!(live.state, State::Open(_)) => return,
                None => return,
                Some(live) if live.until <= now => "Its time was up.",
                Some(live) if live.seen + UNSEEN <= now => "Nobody was looking.",
                Some(_) => continue,
            };
            let _ = self.close(&token, why.into()).await;
            return;
        }
    }

    fn over(&self, token: &Digest, why: String) -> Option<Arc<View>> {
        let mut held = self.held();
        let live = held.as_mut().filter(|l| l.token == *token)?;
        match std::mem::replace(&mut live.state, State::Closed(why)) {
            State::Open(view) => Some(view),
            _ => None,
        }
    }

    /// Closes it in a task of its own: whoever asked may be gone before it
    /// has closed, and a browser let go of half way is killed, with what
    /// the owner has just signed in to not written out.
    async fn close(&self, token: &Digest, why: String) -> Result<Value, Refused> {
        let (lives, token) = (self.clone(), *token);
        let closing = tokio::spawn(async move {
            if let Some(view) = lives.over(&token, why.clone()) {
                if let Err(e) = view.end().await {
                    let why = format!("{why} It did not close cleanly: {e:#}");
                    lives.over(&token, why.clone());
                    return why;
                }
            }
            why
        });
        let why = closing
            .await
            .map_err(|_| Refused::new(500, "the site did not close"))?;
        Ok(json!({ "state": "closed", "why": why }))
    }

    /// Deletes what the browser of a site that is not on the list had kept,
    /// once nothing has it open. Nothing opens one that is not on it.
    pub(super) async fn forget(
        &self,
        name: String,
        forgetter: Forgetter,
        signings: crate::signing::Signings,
    ) -> anyhow::Result<()> {
        let _turn = self.starting.clone().lock_owned().await;
        let view = {
            let mut held = self.held();
            let live = held.as_mut().filter(|l| l.site.name == name);
            live.map(|l| {
                let why = State::Closed("The site was removed.".into());
                std::mem::replace(&mut l.state, why)
            })
        };
        if let Some(State::Open(view)) = view {
            let _ = view.end().await;
        }
        signings.give_way(&name).await;
        let until = Instant::now() + LETS_GO;
        loop {
            match forgetter(name.clone()).await {
                Err(e) if e.is::<crate::site::Busy>() && Instant::now() < until => {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                done => return done,
            }
        }
    }

    /// Ends whatever view there is, whoever has it.
    pub(super) fn end_all(&self) {
        if let Some(State::Open(view)) = self.held().take().map(|l| l.state) {
            let starting = self.starting.clone();
            tokio::spawn(async move {
                let _turn = starting.lock_owned().await;
                view.end().await
            });
        }
    }

    pub(super) fn is(&self, token: Option<&HeaderValue>) -> Result<Digest, Refused> {
        let given = token.map(|t| Digest::of(t.as_bytes()));
        match (given, self.held().as_ref()) {
            (Some(given), Some(live)) if live.token == given => Ok(given),
            _ => Err(Refused::new(401, "open the site with your passkey first")),
        }
    }

    fn view(&self, token: &Digest) -> Result<Arc<View>, Refused> {
        match self.held().as_ref().filter(|l| l.token == *token) {
            Some(Live {
                state: State::Open(view),
                ..
            }) => Ok(view.clone()),
            _ => Err(Refused::new(409, "the site is not open")),
        }
    }

    /// The page as it is, or as it next becomes: one that looks just as it
    /// did is waited on, so that a change is on its way as it happens.
    pub(super) async fn look(&self, token: &Digest, asked: Looking) -> Result<Value, Refused> {
        let view = match self.held().as_mut().filter(|l| l.token == *token) {
            Some(live) => {
                live.seen = Instant::now();
                match &live.state {
                    State::Starting => return Ok(json!({ "state": "starting" })),
                    State::Closed(why) => return Ok(json!({ "state": "closed", "why": why })),
                    State::Open(view) => view.clone(),
                }
            }
            None => return Err(Refused::new(401, "open the site with your passkey first")),
        };
        let until = Instant::now() + WAITS;
        loop {
            let look = view
                .look((asked.width, asked.height))
                .await
                .map_err(trouble)?;
            if look.signed_in {
                return self.close(token, "You are signed in.".into()).await;
            }
            let mut shown = look.address.clone().into_bytes();
            shown.extend(look.picture.iter().flatten());
            let seen = Digest::of(&shown);
            if asked.seen == Some(seen) && Instant::now() < until {
                tokio::time::sleep(BETWEEN).await;
                continue;
            }
            return Ok(json!({
                "state": "open",
                "address": look.address,
                "picture": look.picture.map(|p| STANDARD.encode(p)),
                "seen": seen,
                "dots": crate::site::DOTS,
                "unlisted": view.unlisted(),
            }));
        }
    }

    /// The stored login goes into the page the owner is looking at. They
    /// opened this very site with a passkey, and the entry's own approval
    /// says where its value may be typed.
    pub(super) async fn fill(&self, token: &Digest, service: &Service) -> Result<Value, Refused> {
        let view = self.view(token)?;
        let site = self
            .held()
            .as_ref()
            .filter(|l| l.token == *token)
            .map(|l| l.site.clone());
        let site = site.ok_or_else(|| Refused::new(409, "the site is not open"))?;
        let filled = service.fill_for_the_owner(&site, &view).await;
        filled.map_err(|why| Refused::new(409, format!("Not filled in: {why}")))?;
        Ok(json!({ "done": true }))
    }

    pub(super) async fn act(&self, token: &Digest, hand: Hand) -> Result<Value, Refused> {
        self.view(token)?.act(&hand).await.map_err(trouble)?;
        Ok(json!({ "done": true }))
    }

    /// `text` is the whole of a request, and is wiped here.
    pub(super) async fn type_text(&self, token: &Digest, text: Bytes) -> Result<Value, Refused> {
        let typed = Zeroizing::new(text.to_vec());
        if let Ok(mut text) = text.try_into_mut() {
            text.zeroize();
        }
        let typed = std::str::from_utf8(&typed)
            .map_err(|_| Refused::new(400, "that request cannot be read"))?;
        self.view(token)?.type_text(typed).await.map_err(trouble)?;
        Ok(json!({ "done": true }))
    }

    /// The owner says they are signed in: the start page is asked.
    pub(super) async fn check(&self, token: &Digest) -> Result<Value, Refused> {
        match self.view(token)?.check().await.map_err(trouble)? {
            None => self.close(token, "You are signed in.".into()).await,
            Some(at) => Err(Refused::new(
                409,
                format!(
                    "Not yet: the site has to show your account name on the page it starts at, \
                     and it is at {at}. If that is where it goes once you are signed in, \
                     change the site to start there."
                ),
            )),
        }
    }

    pub(super) async fn stop(&self, token: &Digest) -> Result<Value, Refused> {
        self.close(token, "You closed it.".into()).await
    }
}
