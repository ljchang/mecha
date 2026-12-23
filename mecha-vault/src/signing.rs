//! Signing in to an enrolled site with nobody there (docs/BROWSER-DESIGN.md
//! §5): the vault opens the site, says what its page asks for, is told
//! which field is which, fills them, and says whether the site then shows
//! the enrolled account.
//!
//! The asker is mecha's own code, which has a pass with no tools choose
//! among the fields. The vault takes no more from it than a choice: which
//! entry is used, where its value may go and whose account it must land in
//! are the owner's, from the enrolment and the approval.
//!
//! - *A password is typed once in an attempt, and so is a code.* A site
//!   that asks again did not take it, and trying again is how an account
//!   gets locked.
//! - *Every way out closes the browser* and does not kill it: that is when
//!   being signed in is written down.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::enrolled::Site;
use crate::entry::{Handle, Kind};
use crate::proto::{RefusalKind, Response};
use crate::seal::Secret;
use crate::service::Service;
use crate::site::signin::{Form, Reading, Values};
use crate::site::view::{Place, View};
use crate::totp::Seed;

/// How many pages one sign-in may go through.
const STEPS: usize = 5;
/// How long a page has to become the next one.
const NEXT: Duration = Duration::from_secs(12);
/// How long a choice may take before the site is closed.
const CHOICE: Duration = Duration::from_secs(180);
/// A code with less than this left would be stale when it arrives.
const FRESH: u64 = 5;

/// Where a sign-in is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Step {
    /// The site shows the enrolled account.
    SignedIn,
    /// Which field is which? `turn` goes back with the answer.
    Choose { turn: String, reading: Reading },
    /// It needs the owner, and why.
    Owner { why: String },
}

/// What one choice needs of the store.
pub(crate) struct Login {
    pub(crate) origins: Vec<String>,
    pub(crate) name: String,
    pub(crate) password: Option<Secret>,
    pub(crate) code: Option<Zeroizing<String>>,
}

pub(crate) enum Next {
    SignedIn,
    Choose(Reading),
    Owner(String),
}

/// One site, open and being signed in to.
pub(crate) struct Attempt {
    view: View,
    steps: usize,
    password_given: bool,
    code_given: bool,
}

impl Attempt {
    pub(crate) fn of(view: View) -> Attempt {
        Attempt {
            view,
            steps: 0,
            password_given: false,
            code_given: false,
        }
    }

    pub(crate) async fn begin(&self) -> Next {
        match self.view.check().await {
            Ok(None) => Next::SignedIn,
            Ok(Some(_)) => match self.view.read_sign_in().await {
                Ok(reading) if !reading.fields.is_empty() => Next::Choose(reading),
                Ok(_) => Next::Owner("the site shows nothing to sign in with".into()),
                Err(e) => Next::Owner(format!("the site's page could not be read: {e:#}")),
            },
            Err(e) => Next::Owner(format!("the site did not open: {e:#}")),
        }
    }

    /// Whether what `form` asks for may be given at all, before any of it is
    /// taken out of the store.
    pub(crate) fn may_give(&self, form: &Form) -> Result<(), String> {
        if form.password.is_some() && self.password_given {
            return Err("the site asked for the password again, so it may be wrong".into());
        }
        if form.code.is_some() && self.code_given {
            return Err("the site asked for a code again, so it was not taken".into());
        }
        if self.steps >= STEPS {
            return Err("the site asks for more steps than a sign-in has".into());
        }
        Ok(())
    }

    /// Fills in what was chosen and waits for what comes of it. An empty
    /// choice says the page is not one to sign in on.
    pub(crate) async fn choose(&mut self, before: &Reading, form: &Form, login: &Login) -> Next {
        if form.name.or(form.password).or(form.code).is_none() {
            return self
                .settle("this page is not one the vault can sign in on")
                .await;
        }
        let password = match &login.password {
            Some(secret) => match std::str::from_utf8(secret.expose()) {
                Ok(password) => Some(password),
                Err(_) => return Next::Owner("the stored password is not text".into()),
            },
            None => None,
        };
        let values = Values {
            origins: login.origins.clone(),
            name: &login.name,
            password,
            code: login.code.as_deref().map(String::as_str),
        };
        self.steps += 1;
        self.password_given |= form.password.is_some();
        self.code_given |= form.code.is_some();
        if let Err(e) = self.view.fill(form, &values).await {
            return Next::Owner(format!("the sign-in was not filled in: {e:#}"));
        }
        let until = Instant::now() + NEXT;
        let mut last = None;
        while Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(300)).await;
            if self.view.signed_in().await.unwrap_or(false) {
                return Next::SignedIn;
            }
            let now = self.view.read_sign_in().await.ok();
            let now = now.filter(|r| !r.fields.is_empty() && r != before);
            // Twice the same: a page still being put together is not asked
            // about half made.
            match now {
                Some(reading) if last.as_ref() == Some(&reading) => return Next::Choose(reading),
                other => last = other,
            }
        }
        self.settle("the password may be wrong, or it wants something only you can do")
            .await
    }

    /// Asks the page the site starts at, which has the last word.
    async fn settle(&self, otherwise: &str) -> Next {
        match self.view.check().await {
            Ok(None) => Next::SignedIn,
            Ok(Some(_)) => Next::Owner(format!("the site does not show your account: {otherwise}")),
            Err(e) => Next::Owner(format!("the site stopped answering: {e:#}")),
        }
    }

    pub(crate) async fn end(self) -> anyhow::Result<()> {
        self.view.end().await
    }
}

struct Held {
    turn: String,
    site: Site,
    attempt: Attempt,
    reading: Reading,
}

/// The sign-in there is, one at a time.
#[derive(Default, Clone)]
pub(crate) struct Signings(Arc<tokio::sync::Mutex<Option<Held>>>);

fn busy() -> Response {
    Response::refused(RefusalKind::Full, "another sign-in is under way")
}

impl Service {
    /// The entry that signs in to `site`, as approved, and its values that
    /// `form` has a place for.
    fn login(&self, site: &Site, form: &Form) -> Result<Login, String> {
        let words = |e: &dyn std::fmt::Display| e.to_string();
        let handle = site.signs_in_with().map_err(|e| words(&e))?;
        let (mut login, handle, approved) = self.with_store(|store, definitions, _| {
            let approved =
                crate::service::approved_for(definitions, &handle).map_err(|e| words(&e))?;
            let entry = store.usable(&handle, &approved).map_err(|e| words(&e))?;
            let name = entry.username.clone().unwrap_or(site.account.clone());
            let origins = entry.origins.iter().map(|o| o.to_string()).collect();
            let login = Login {
                origins,
                name,
                password: None,
                code: None,
            };
            Ok::<_, String>((login, handle, approved))
        })?;
        if form.password.is_some() {
            let taken = self.with_store(|store, _, now| store.take(&handle, &approved, now));
            login.password = Some(taken.map_err(|e| words(&e))?.1);
        }
        if form.code.is_some() {
            let seed = Handle::new(&site.name, Kind::TotpSeed).map_err(|e| words(&e))?;
            let (entry, secret, now) = self.with_store(|store, definitions, now| {
                let approved =
                    crate::service::approved_for(definitions, &seed).map_err(|e| words(&e))?;
                let (entry, secret) = store.take(&seed, &approved, now).map_err(|e| words(&e))?;
                Ok::<_, String>((entry, secret, now))
            })?;
            // A code goes only where its own entry is for as well.
            login
                .origins
                .retain(|o| entry.origins.iter().any(|e| e.to_string() == *o));
            let text = std::str::from_utf8(secret.expose()).unwrap_or_default();
            let seed = Seed::parse(text).map_err(|why| format!("the stored code seed: {why}"))?;
            login.code = Some(seed.code(now));
        }
        Ok(login)
    }

    /// How long to wait for a code worth typing. By the usual thirty
    /// seconds: a seed with another period is at worst waited for a little.
    fn code_wait(&self) -> Duration {
        let left = 30 - self.with_store(|_, _, now| now) % 30;
        Duration::from_secs(if left < FRESH { left } else { 0 })
    }

    /// Opens an enrolled site and says where its sign-in is.
    pub(crate) async fn sign_in(&self, name: &str) -> Response {
        let Ok(mut held) = self.signings.0.try_lock() else {
            return busy();
        };
        if held.is_some() {
            return busy();
        }
        let site = self.with_store(|store, _, _| store.sites());
        let site = match site.map(|all| all.into_iter().find(|s| s.name == name)) {
            Ok(Some(site)) => site,
            Ok(None) => {
                return Response::refused(
                    RefusalKind::NoSuchEntry,
                    "no site of that name is set up",
                )
            }
            Err(e) => return e.into(),
        };
        let Some(opener) = self.site_opener() else {
            return Response::refused(RefusalKind::Invalid, "the vault has no browser here");
        };
        // Nothing is opened for an entry that would not be used.
        if let Err(why) = self.login(&site, &Form::default()) {
            return Response::SignIn {
                step: Step::Owner { why },
            };
        }
        let place = Place::of(&site);
        let attempt = match opener(site.clone(), place).await {
            Ok(view) => Attempt::of(view),
            Err(e) => {
                let why = format!("the site did not open: {e:#}");
                return Response::SignIn {
                    step: Step::Owner { why },
                };
            }
        };
        let next = attempt.begin().await;
        self.keep(&mut held, site, attempt, next).await
    }

    /// Goes on with the sign-in that `turn` was given for.
    pub(crate) async fn sign_in_with(&self, turn: &str, form: &Form) -> Response {
        let Ok(mut slot) = self.signings.0.try_lock() else {
            return busy();
        };
        let Some(mut held) = slot.take_if(|h| h.turn == turn) else {
            return Response::refused(RefusalKind::NotWhatWasShown, "that sign-in is over");
        };
        let login = match held.attempt.may_give(form) {
            Ok(()) => {
                if form.code.is_some() {
                    tokio::time::sleep(self.code_wait()).await;
                }
                self.login(&held.site, form)
            }
            Err(why) => Err(why),
        };
        let next = match login {
            Ok(login) => held.attempt.choose(&held.reading, form, &login).await,
            Err(why) => Next::Owner(why),
        };
        self.keep(&mut slot, held.site, held.attempt, next).await
    }

    async fn keep(
        &self,
        slot: &mut Option<Held>,
        site: Site,
        attempt: Attempt,
        next: Next,
    ) -> Response {
        let step = match next {
            Next::Choose(reading) => match crate::page::a_token() {
                Ok(turn) => {
                    *slot = Some(Held {
                        turn: turn.clone(),
                        site,
                        attempt,
                        reading: reading.clone(),
                    });
                    self.forget_in_time(turn.clone());
                    return Response::SignIn {
                        step: Step::Choose { turn, reading },
                    };
                }
                Err(why) => Step::Owner { why },
            },
            Next::SignedIn => Step::SignedIn,
            Next::Owner(why) => Step::Owner { why },
        };
        // What it is signed in to is written down as it closes, so one that
        // did not close is not said to be signed in.
        let step = match (attempt.end().await, step) {
            (Err(e), Step::SignedIn) => Step::Owner {
                why: format!("the site did not close cleanly: {e:#}"),
            },
            (_, step) => step,
        };
        Response::SignIn { step }
    }

    /// Closes the site if nobody comes back with a choice.
    fn forget_in_time(&self, turn: String) {
        let signings = self.signings.clone();
        tokio::spawn(async move {
            tokio::time::sleep(CHOICE).await;
            let left = signings.0.lock().await.take_if(|h| h.turn == turn);
            if let Some(held) = left {
                let _ = held.attempt.end().await;
            }
        });
    }
}
