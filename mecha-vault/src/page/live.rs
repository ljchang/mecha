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
use crate::site::view::{Hand, Place, View};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hyper::header::HeaderValue;
use serde::Deserialize;
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// The longest one view is open.
const LONGEST: Duration = Duration::from_secs(15 * 60);
/// How long it stays open with nobody looking: a phone that was put away.
const UNSEEN: Duration = Duration::from_secs(90);

type Opening = Pin<Box<dyn Future<Output = anyhow::Result<View>> + Send>>;
/// Starts a site's browser, as this system does it.
pub type Opener = Arc<dyn Fn(Site, Place) -> Opening + Send + Sync>;

enum State {
    Starting,
    Open(Arc<View>),
    /// Over, and why, for the device that had it.
    Closed(String),
}

struct Live {
    token: Digest,
    state: State,
    until: Instant,
    seen: Instant,
}

/// The view there is, if there is one.
#[derive(Default, Clone)]
pub(super) struct Lives(Arc<Mutex<Option<Live>>>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Screen {
    width: u32,
    height: u32,
}

fn trouble(e: anyhow::Error) -> Refused {
    Refused::new(409, format!("{e:#}"))
}

impl Lives {
    fn held(&self) -> std::sync::MutexGuard<'_, Option<Live>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Opens `site`, in place of a view already open. What a passkey was
    /// checked for is the caller's to have settled.
    pub(super) fn open(&self, site: Site, opener: Opener) -> Result<Value, Refused> {
        let token: [u8; 32] = random().map_err(|why| Refused::new(500, why))?;
        let token = URL_SAFE_NO_PAD.encode(token);
        let given = Digest::of(token.as_bytes());
        let now = Instant::now();
        let before = self.held().replace(Live {
            token: given,
            state: State::Starting,
            until: now + LONGEST,
            seen: now,
        });
        let lives = self.clone();
        tokio::spawn(async move {
            // The one before may be this same site, whose profile one
            // browser holds at a time.
            if let Some(State::Open(view)) = before.map(|l| l.state) {
                let _ = view.end().await;
            }
            let place = Place::of(&site);
            match opener(site, place).await {
                Ok(view) => lives.watch(given, Arc::new(view)).await,
                Err(e) => drop(lives.over(&given, format!("The site did not open: {e:#}"))),
            }
        });
        Ok(json!({ "view": token }))
    }

    /// Puts the view up, and takes it down when its time comes.
    async fn watch(&self, token: Digest, view: Arc<View>) {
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

    async fn close(&self, token: &Digest, why: String) -> Result<Value, Refused> {
        if let Some(view) = self.over(token, why.clone()) {
            // Killed instead: what it was signed in to may not be kept.
            if let Err(e) = view.end().await {
                let why = format!("{why} It did not close cleanly: {e:#}");
                self.over(token, why.clone());
                return Ok(json!({ "state": "closed", "why": why }));
            }
        }
        Ok(json!({ "state": "closed", "why": why }))
    }

    /// Ends whatever view there is, whoever has it.
    pub(super) fn end_all(&self) {
        if let Some(State::Open(view)) = self.held().take().map(|l| l.state) {
            tokio::spawn(async move { view.end().await });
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

    pub(super) async fn look(&self, token: &Digest, screen: Screen) -> Result<Value, Refused> {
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
        let look = view
            .look((screen.width, screen.height))
            .await
            .map_err(trouble)?;
        if look.signed_in {
            return self.close(token, "You are signed in.".into()).await;
        }
        Ok(json!({
            "state": "open",
            "address": look.address,
            "picture": look.picture.map(|p| STANDARD.encode(p)),
        }))
    }

    pub(super) async fn act(&self, token: &Digest, hand: Hand) -> Result<Value, Refused> {
        self.view(token)?.act(&hand).await.map_err(trouble)?;
        Ok(json!({ "done": true }))
    }

    /// The owner says they are signed in: the start page is asked.
    pub(super) async fn check(&self, token: &Digest) -> Result<Value, Refused> {
        match self.view(token)?.check().await.map_err(trouble)? {
            true => self.close(token, "You are signed in.".into()).await,
            false => Err(Refused::new(
                409,
                "the page the site starts at does not show the account name you gave",
            )),
        }
    }

    pub(super) async fn stop(&self, token: &Digest) -> Result<Value, Refused> {
        self.close(token, "You closed it.".into()).await
    }
}
