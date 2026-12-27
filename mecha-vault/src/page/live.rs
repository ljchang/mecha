//! The live view as the page serves it: one at a time, opened by a passkey
//! over the site as it was shown, and driven with a token of its own.
//!
//! It is one of two kinds. In the vault's own browser the vault reads the page
//! and can fill in the login. In a window ([`crate::site::window`]) it can do
//! neither: the owner signs in by hand, in an ordinary Chrome, at a site that
//! lets nothing else in. Whether that worked is asked of the vault's own
//! browser, opened after it, since that is what will use the site.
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
use crate::site::window::{Size, Window};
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

type Showing = Pin<Box<dyn Future<Output = anyhow::Result<Window>> + Send>>;
/// Opens a site in a window for the owner to sign in to.
pub type Windows = Arc<dyn Fn(Site, Size) -> Showing + Send + Sync>;

type Forgetting = Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>>;
/// Deletes what a site's browser kept, given the site's name.
pub type Forgetter = Arc<dyn Fn(String) -> Forgetting + Send + Sync>;
/// How long a browser that was closed has to let its profile go.
const LETS_GO: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });

/// What the owner has in front of them.
#[derive(Clone)]
enum Shown {
    Page(Arc<View>),
    /// And what opens the vault's own browser, to see what came of it.
    Window(Arc<Window>, Opener),
}

impl Shown {
    async fn end(&self) -> anyhow::Result<()> {
        match self {
            Shown::Page(view) => view.end().await,
            Shown::Window(window, _) => window.end().await,
        }
    }
}

enum State {
    Starting,
    Open(Shown),
    /// The owner said they signed in. The window is closed and then the
    /// vault's browser looks; until it is, the site still has one open.
    Checking(Shown),
    /// Over, and why, for the device that had it.
    Closed(String),
}

impl State {
    /// What may still be running, for whoever has to end it.
    fn running(self) -> Option<Shown> {
        match self {
            State::Open(shown) | State::Checking(shown) => Some(shown),
            State::Starting | State::Closed(_) => None,
        }
    }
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
    /// What the page has, as it was named. The answer waits a moment for
    /// something else.
    seen: Option<Value>,
}

fn trouble(e: anyhow::Error) -> Refused {
    Refused::new(409, format!("{e:#}"))
}

impl Lives {
    fn held(&self) -> std::sync::MutexGuard<'_, Option<Live>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(test)]
    pub(super) async fn hold_starting(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.starting.clone().lock_owned().await
    }

    /// Opens `site`, in place of a view already open. What a passkey was
    /// checked for is the caller's to have settled.
    pub(super) fn open(
        &self,
        site: Site,
        opener: Opener,
        signings: crate::signing::Signings,
    ) -> Result<Value, Refused> {
        let visit = Visit::of(&site);
        let opening = async move { Ok(Shown::Page(Arc::new(opener(visit).await?))) };
        self.start(site, opening, signings)
    }

    /// The same, in a window. `opener` is for the look that comes after.
    pub(super) fn open_window(
        &self,
        site: Site,
        size: Size,
        windows: Windows,
        opener: Opener,
        signings: crate::signing::Signings,
    ) -> Result<Value, Refused> {
        let of = site.clone();
        let opening = async move {
            let window = windows(of, size).await?;
            Ok(Shown::Window(Arc::new(window), opener))
        };
        self.start(site, opening, signings)
    }

    /// `opening` is waited for once nothing else has the site.
    fn start(
        &self,
        site: Site,
        opening: impl Future<Output = anyhow::Result<Shown>> + Send + 'static,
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
            if let Some(view) = before.and_then(|l| l.state.running()) {
                let _ = view.end().await;
            }
            let ours = |l: &Live| l.token == given && matches!(l.state, State::Starting);
            if !lives.held().as_ref().is_some_and(ours) {
                // Over before it began: the site may have been removed, and
                // a browser would make it a profile again.
                return;
            }
            signings.give_way(&site.name).await;
            match opening.await {
                Ok(shown) => lives.watch(given, shown, turn).await,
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
    async fn watch(&self, token: Digest, view: Shown, turn: tokio::sync::OwnedMutexGuard<()>) {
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

    fn over(&self, token: &Digest, why: String) -> Option<Shown> {
        let mut held = self.held();
        let live = held.as_mut().filter(|l| l.token == *token)?;
        std::mem::replace(&mut live.state, State::Closed(why)).running()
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
        if let Some(view) = view.and_then(State::running) {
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
        if let Some(view) = self.held().take().and_then(|l| l.state.running()) {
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

    fn shown(&self, token: &Digest) -> Result<Shown, Refused> {
        match self.held().as_ref().filter(|l| l.token == *token) {
            Some(Live {
                state: State::Open(shown),
                ..
            }) => Ok(shown.clone()),
            _ => Err(Refused::new(409, "the site is not open")),
        }
    }

    /// The page as it is, or as it next becomes: one that looks just as it
    /// did is waited on, so that a change is on its way as it happens.
    pub(super) async fn look(&self, token: &Digest, asked: Looking) -> Result<Value, Refused> {
        let shown = match self.held().as_mut().filter(|l| l.token == *token) {
            Some(live) => {
                live.seen = Instant::now();
                match &live.state {
                    State::Starting => return Ok(json!({ "state": "starting" })),
                    State::Closed(why) => return Ok(json!({ "state": "closed", "why": why })),
                    State::Checking(_) => return Ok(json!({ "state": "checking" })),
                    State::Open(shown) => shown.clone(),
                }
            }
            None => return Err(Refused::new(401, "open the site with your passkey first")),
        };
        let until = Instant::now() + WAITS;
        let view = match shown {
            Shown::Page(view) => view,
            Shown::Window(window, _) => return look_at(&window, asked.seen, until).await,
        };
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
            let seen = json!(Digest::of(&shown));
            if asked.seen.as_ref() == Some(&seen) && Instant::now() < until {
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
        let Shown::Page(view) = self.shown(token)? else {
            return Err(Refused::new(409, "in this window you type it yourself"));
        };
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
        let done = match self.shown(token)? {
            Shown::Page(view) => view.act(&hand).await,
            Shown::Window(window, _) => window.act(hand).await,
        };
        done.map_err(trouble)?;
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
        let done = match self.shown(token)? {
            Shown::Page(view) => view.type_text(typed).await,
            Shown::Window(window, _) => window.type_text(typed).await,
        };
        done.map_err(trouble)?;
        Ok(json!({ "done": true }))
    }

    /// The owner says they are signed in: the start page is asked. After a
    /// window it is asked in the vault's own browser, which takes a while, so
    /// a look says how it went.
    pub(super) async fn check(
        &self,
        token: &Digest,
        signings: crate::signing::Signings,
    ) -> Result<Value, Refused> {
        let view = match self.shown(token)? {
            Shown::Page(view) => view,
            Shown::Window(window, opener) => {
                let site = {
                    let mut held = self.held();
                    let live = held.as_mut().filter(|l| l.token == *token);
                    let live = live.filter(|l| matches!(l.state, State::Open(_)));
                    let live = live.ok_or_else(|| Refused::new(409, "the site is not open"))?;
                    live.state = State::Checking(Shown::Window(window.clone(), opener.clone()));
                    live.site.clone()
                };
                let (lives, token) = (self.clone(), *token);
                tokio::spawn(async move {
                    // Nothing else opens the site between the two.
                    let _turn = lives.starting.clone().lock_owned().await;
                    let closed = window.end().await;
                    let ours = |l: &Live| l.token == token && matches!(l.state, State::Checking(_));
                    if !lives.held().as_ref().is_some_and(ours) {
                        // Over meanwhile: the site may have been removed, and
                        // a browser would make it a profile again.
                        return;
                    }
                    signings.give_way(&site.name).await;
                    let mut why = what_came_of_it(&site, &opener).await;
                    if let Err(e) = closed {
                        why = format!("{why} The window did not close cleanly: {e:#}");
                    }
                    let mut held = lives.held();
                    if let Some(live) = held.as_mut().filter(|l| ours(l)) {
                        live.state = State::Closed(why);
                    }
                });
                return Ok(json!({ "state": "checking" }));
            }
        };
        match view.check().await.map_err(trouble)? {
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

/// [`Lives::look`] at a window. Where it is, its own address bar says.
async fn look_at(window: &Window, seen: Option<Value>, until: Instant) -> Result<Value, Refused> {
    // In words, since a script's numbers do not reach as far.
    let seen = seen.and_then(|s| s.as_str()?.parse().ok());
    loop {
        let look = window.look(seen).await.map_err(trouble)?;
        if look.jpeg.is_none() && Instant::now() < until {
            tokio::time::sleep(BETWEEN).await;
            continue;
        }
        return Ok(json!({
            "state": "open",
            "window": true,
            "picture": look.jpeg.map(|p| STANDARD.encode(p)),
            "seen": look.seen.to_string(),
            "dots": crate::site::DOTS,
            "unlisted": window.unlisted(),
        }));
    }
}

/// Opens the site as the vault does for itself, and says whether it is signed
/// in there.
async fn what_came_of_it(site: &Site, opener: &Opener) -> String {
    let until = Instant::now() + LETS_GO;
    let view = loop {
        match opener(Visit::of(site)).await {
            Err(e) if e.is::<crate::site::Busy>() && Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            opened => break opened,
        }
    };
    let found = match view {
        Ok(view) => {
            let found = view.check().await;
            let _ = view.end().await;
            found
        }
        Err(e) => Err(e),
    };
    let name = &site.name;
    match found {
        Ok(None) => format!("The vault is signed in to {name}."),
        Ok(Some(at)) => format!(
            "The vault is not signed in to {name}. It opened the site after you, and the page it \
             starts at does not show your account name: it is at {at}. If you did sign in, the \
             site may keep each browser apart, or show the name on another page, which you can \
             change the site to start at."
        ),
        Err(e) => format!("Whether the vault is signed in to {name} is not known: {e:#}"),
    }
}
