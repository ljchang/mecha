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
//! - *Nor is a password or a code's seed that failed used in the next
//!   attempt*, for an hour or until what is stored for the site changes: the
//!   asker may ask as often as it likes, and the account is the owner's. An
//!   attempt nobody finished has failed too. In memory only, so a vault that
//!   starts again forgets it.
//! - *The owner comes first.* The live view of a site ends a sign-in that is
//!   waiting for a choice.
//! - *Every way out closes the browser* and does not kill it: that is when
//!   being signed in is written down.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::enrolled::Site;
use crate::entry::{Digest, Handle, Kind};
use crate::proto::{RefusalKind, Response};
use crate::seal::Secret;
use crate::service::Service;
use crate::site::signin::{Form, Reading, Values};
use crate::site::view::{View, Visit};
use crate::totp::Seed;

/// How long one step may work, under what the client waits (`SIGNING`) with
/// room for closing the site.
const WORK: Duration = Duration::from_secs(80);
/// How many pages one sign-in may go through.
const STEPS: usize = 5;
/// How long a page has to become the next one.
const NEXT: Duration = Duration::from_secs(12);
/// How long a choice may take before the site is closed.
const CHOICE: Duration = Duration::from_secs(180);
/// A code with less than this left would be stale when it arrives.
const FRESH: u64 = 5;

/// How long a password or a seed that did not sign in is left alone.
const REST: Duration = Duration::from_secs(60 * 60);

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
    /// The entries whose values these are, each as this value of it.
    pub(crate) entries: Vec<Digest>,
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
                Ok(reading) if self.worth_asking(&reading) => Next::Choose(reading),
                Ok(_) => Next::Owner("the site shows nothing to sign in with".into()),
                Err(e) => Next::Owner(format!("the site's page could not be read: {e:#}")),
            },
            Err(e) => Next::Owner(format!("the site did not open: {e:#}")),
        }
    }

    /// A page with nothing to fill in may lead to the sign-in, until a
    /// secret is typed. After that it may be the owner's account, where
    /// nothing is pressed.
    fn worth_asking(&self, reading: &Reading) -> bool {
        let before = !self.password_given && !self.code_given;
        !reading.fields.is_empty() || (before && !reading.presses.is_empty())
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
    /// choice says the page is not one to sign in on, and only a press that
    /// it leads to one.
    pub(crate) async fn choose(&mut self, before: &Reading, form: &Form, login: &Login) -> Next {
        let typed = form.name.or(form.password).or(form.code).is_some();
        let leads_on = form.press.is_some() && !self.password_given && !self.code_given;
        if !typed && !leads_on {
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
            let now = now.filter(|r| self.worth_asking(r) && r != before);
            // Twice the same: a page still being put together is not asked
            // about half made.
            match now {
                Some(reading) if last.as_ref() == Some(&reading) => return Next::Choose(reading),
                other => last = other,
            }
        }
        self.settle(if self.password_given || self.code_given {
            "the password may be wrong, or it wants something only you can do"
        } else {
            "its sign-in did not go on from there"
        })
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

/// What is stored for a site and approved. A value rests only while this is
/// what it was tried with: a code's key added since is reason to try again.
/// None is not known, which is no reason to.
type Stored = Option<Vec<Digest>>;

/// What an attempt took out of the store, and what there was.
#[derive(Default)]
struct Tried {
    taken: Vec<Digest>,
    stored: Stored,
}

struct Held {
    tried: Tried,
    turn: String,
    site: Site,
    attempt: Attempt,
    reading: Reading,
}

/// The sign-in there is, one at a time.
#[derive(Default, Clone)]
pub(crate) struct Signings {
    one: Arc<tokio::sync::Mutex<Option<Held>>>,
    /// The entries whose value did not sign in, with what, and when.
    failed: Arc<std::sync::Mutex<Vec<(Digest, Stored, Instant)>>>,
    /// The site open to be read. Here because it stands in the owner's way as
    /// a sign-in does, and gives way with it.
    pub(crate) readings: crate::reading::Readings,
}

impl Signings {
    /// Ends a sign-in to `site` that is waiting for a choice, and waits for
    /// one that is at work: the owner wants the site.
    pub(crate) async fn give_way(&self, site: &str) {
        self.readings.give_way(site).await;
        let held = self.one.lock().await.take_if(|h| h.site.name == site);
        if let Some(held) = held {
            let _ = held.attempt.end().await;
        }
    }

    /// Whether `site` is being signed in to. One at work counts, whichever it is.
    pub(crate) fn has(&self, site: &str) -> bool {
        let one = self.one.try_lock();
        one.map_or(true, |held| {
            held.as_ref().is_some_and(|h| h.site.name == site)
        })
    }

    fn rests(&self, entry: &Digest, stored: &Stored) -> bool {
        let mut failed = self.failed.lock().unwrap_or_else(|e| e.into_inner());
        failed.retain(|(_, _, at)| at.elapsed() < REST);
        let unchanged = |with: &Stored| with == stored || with.is_none() || stored.is_none();
        failed
            .iter()
            .any(|(e, with, _)| e == entry && unchanged(with))
    }

    /// An attempt is over and its site did not say it was signed in. Only
    /// what was typed has failed: a page that could not be filled in says
    /// nothing of the password.
    fn failed(&self, tried: Tried, attempt: &Attempt) {
        if attempt.view.was_given_a_secret() {
            let mut failed = self.failed.lock().unwrap_or_else(|e| e.into_inner());
            let Tried { taken, stored } = tried;
            failed.extend(
                taken
                    .into_iter()
                    .map(|e| (e, stored.clone(), Instant::now())),
            );
        }
    }
}

/// What a site is given to answer in, so whoever asked is still there when
/// it has not.
async fn in_time(began: Instant, next: impl std::future::Future<Output = Next>) -> Next {
    let next = tokio::time::timeout_at(began + WORK, next).await;
    next.unwrap_or_else(|_| Next::Owner("the site took too long to answer".into()))
}

fn busy() -> Response {
    Response::refused(RefusalKind::Full, "another sign-in is under way")
}

impl Service {
    /// The entry that signs in to `site`, as approved, and its values that
    /// `form` has a place for. One that failed rests from mecha, and not from
    /// the owner, who is there to see it.
    pub(crate) fn login(&self, site: &Site, form: &Form, by_owner: bool) -> Result<Login, String> {
        let words = |e: &dyn std::fmt::Display| e.to_string();
        let handle = site.signs_in_with().map_err(|e| words(&e))?;
        let (mut login, handle, approved) = self.with_store(|store, definitions, _| {
            let approved =
                crate::service::approved_for(definitions, &handle).map_err(|e| words(&e))?;
            let entry = store.usable(&handle, &approved).map_err(|e| words(&e))?;
            let name = entry.username.clone().unwrap_or(site.account.clone());
            let origins = entry.origins.iter().map(|o| o.to_string()).collect();
            let login = Login {
                entries: Vec::new(),
                origins,
                name,
                password: None,
                code: None,
            };
            Ok::<_, String>((login, handle, approved))
        })?;
        if form.password.is_some() {
            let entry = self.with_store(|store, _, _| store.usable(&handle, &approved));
            let entry = entry.map_err(|e| words(&e))?.binding();
            if !by_owner {
                self.rested(site, &entry, "password")?;
            }
            login.entries.push(entry);
            let taken = self.with_store(|store, _, now| store.take(&handle, &approved, now));
            login.password = Some(taken.map_err(|e| words(&e))?.1);
        }
        Ok(login)
    }

    /// Fills in the login on the page the owner is looking at, and sends
    /// nothing: what else the page asks, and the button, are theirs.
    pub(crate) async fn fill_for_the_owner(&self, site: &Site, view: &View) -> Result<(), String> {
        let words = |e: anyhow::Error| format!("{e:#}");
        let form = view.read_sign_in().await.map_err(words)?.by_its_marks();
        if form.name.or(form.password).is_none() {
            return Err("there is no login to fill in on this page".into());
        }
        let login = self.login(site, &form, true)?;
        let password = login.password.as_ref().map(|p| p.expose());
        let password = password.map(std::str::from_utf8).transpose();
        let values = Values {
            origins: login.origins.clone(),
            name: &login.name,
            password: password.map_err(|_| "the password is not text")?,
            code: None,
        };
        view.put(&form, &values, false).await.map_err(words)
    }

    fn stored(&self, site: &Site) -> Stored {
        self.with_store(|store, definitions, _| {
            [Kind::Password, Kind::TotpSeed]
                .into_iter()
                .filter_map(|kind| {
                    let handle = Handle::new(&site.name, kind).ok()?;
                    let usable = crate::service::approved_for(definitions, &handle)
                        .and_then(|approved| store.usable(&handle, &approved));
                    match usable {
                        Ok(entry) => Some(Some(entry.binding())),
                        Err(crate::store::Refusal::Unreadable(_)) => Some(None),
                        // There is none, or it is not approved.
                        Err(_) => None,
                    }
                })
                .collect()
        })
    }

    fn rested(&self, site: &Site, entry: &Digest, what: &str) -> Result<(), String> {
        if self.signings.rests(entry, &self.stored(site)) {
            return Err(format!(
                "a sign-in with the stored {what} did not finish a short while ago, so it is not \
                 tried again yet: sign in by hand, or change what is stored for this site"
            ));
        }
        Ok(())
    }

    /// A code worth typing: one about to end is waited out. It goes only
    /// where its own entry is for as well.
    async fn add_code(&self, site: &Site, login: &mut Login) -> Result<(), String> {
        let words = |e: &dyn std::fmt::Display| e.to_string();
        let handle = Handle::new(&site.name, Kind::TotpSeed).map_err(|e| words(&e))?;
        let (approved, entry) = self
            .with_store(|store, definitions, _| {
                let approved = crate::service::approved_for(definitions, &handle)?;
                store.usable(&handle, &approved).map(|e| (approved, e))
            })
            .map_err(|e| words(&e))?;
        self.rested(site, &entry.binding(), "code's setup key")?;
        login.entries.push(entry.binding());
        let secret = self.with_store(|store, _, now| store.take(&handle, &approved, now));
        let (entry, secret) = secret.map_err(|e| words(&e))?;
        login
            .origins
            .retain(|o| entry.origins.iter().any(|e| e.to_string() == *o));
        let text = std::str::from_utf8(secret.expose()).unwrap_or_default();
        let seed = Seed::parse(text).map_err(|why| format!("the stored code seed: {why}"))?;
        let now = || self.with_store(|_, _, now| now);
        let left = seed.left(now());
        if left < FRESH {
            tokio::time::sleep(Duration::from_secs(left)).await;
        }
        login.code = Some(seed.code(now()));
        Ok(())
    }

    /// Opens an enrolled site and says where its sign-in is.
    pub(crate) async fn sign_in(&self, name: &str) -> Response {
        let Ok(mut held) = self.signings.one.try_lock() else {
            return busy();
        };
        if held.is_some() || self.signings.readings.has(name) {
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
        // Nothing is opened for an entry the owner has not approved. One that
        // rests is no reason not to look: the owner may have signed in by
        // hand since, and then no password is needed.
        if let Err(why) = self.login(&site, &Form::default(), false) {
            return Response::SignIn {
                step: Step::Owner { why },
            };
        }
        let began = Instant::now();
        let attempt = match opener(Visit::of(&site)).await {
            Ok(view) => Attempt::of(view),
            Err(e) => {
                let why = format!("the site did not open: {e:#}");
                return Response::SignIn {
                    step: Step::Owner { why },
                };
            }
        };
        let next = in_time(began, attempt.begin()).await;
        let tried = Tried {
            stored: self.stored(&site),
            ..Default::default()
        };
        self.keep(&mut held, tried, site, attempt, next).await
    }

    /// Goes on with the sign-in that `turn` was given for.
    pub(crate) async fn sign_in_with(&self, turn: &str, form: &Form) -> Response {
        let Ok(mut slot) = self.signings.one.try_lock() else {
            return busy();
        };
        let Some(mut held) = slot.take_if(|h| h.turn == turn) else {
            return Response::refused(RefusalKind::NotWhatWasShown, "that sign-in is over");
        };
        let login = match held.attempt.may_give(form) {
            Ok(()) => match self.login(&held.site, form, false) {
                Ok(mut login) if form.code.is_some() => {
                    let added = self.add_code(&held.site, &mut login).await;
                    added.map(|()| login)
                }
                login => login,
            },
            Err(why) => Err(why),
        };
        if let Ok(login) = &login {
            held.tried.taken.extend(&login.entries);
        }
        let next = match login {
            Ok(login) => {
                let next = held.attempt.choose(&held.reading, form, &login);
                in_time(Instant::now(), next).await
            }
            Err(why) => Next::Owner(why),
        };
        self.keep(&mut slot, held.tried, held.site, held.attempt, next)
            .await
    }

    async fn keep(
        &self,
        slot: &mut Option<Held>,
        tried: Tried,
        site: Site,
        attempt: Attempt,
        next: Next,
    ) -> Response {
        let step = match next {
            Next::Choose(reading) => match crate::page::a_token() {
                Ok(turn) => {
                    *slot = Some(Held {
                        tried,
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
        if matches!(step, Step::Owner { .. }) {
            self.signings.failed(tried, &attempt);
        }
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
            let left = signings.one.lock().await.take_if(|h| h.turn == turn);
            if let Some(held) = left {
                signings.failed(held.tried, &held.attempt);
                let _ = held.attempt.end().await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::site::view::{tests::Script, Place};
    use serde_json::json;

    fn login() -> Login {
        Login {
            origins: vec!["https://login.acme.example".into()],
            name: "me@example.org".into(),
            password: Some(Secret::new(b"canary".to_vec()).unwrap()),
            code: Some("287082".to_string().into()),
            entries: vec![],
        }
    }

    async fn attempt(script: &Script) -> Attempt {
        let place = Place::of(&crate::enrolled::tests::acme());
        Attempt::of(script.view(place).await.unwrap())
    }

    /// Whatever became of the first time.
    #[tokio::test(start_paused = true)]
    async fn a_password_a_code_and_five_pages_are_all_an_attempt_has() {
        let script = Script::default();
        let none = Reading {
            title: String::new(),
            fields: vec![],
            presses: vec![],
        };
        let of = |name, password, code| Form {
            name,
            password,
            code,
            press: None,
        };
        let (name, password, code) = (
            of(Some(0), None, None),
            of(None, Some(0), None),
            of(None, None, Some(0)),
        );
        for (once, other) in [(&password, &code), (&code, &password)] {
            let mut attempt = attempt(&script).await;
            attempt.may_give(once).unwrap();
            attempt.choose(&none, once, &login()).await;
            assert!(attempt.may_give(once).is_err());
            attempt.may_give(other).unwrap();
        }
        let mut attempt = attempt(&script).await;
        for _ in 0..STEPS {
            attempt.may_give(&name).unwrap();
            attempt.choose(&none, &name, &login()).await;
        }
        assert!(attempt.may_give(&name).is_err());
    }

    /// The name leaves a page open to be read again; a password does not.
    #[tokio::test]
    async fn a_page_is_closed_to_reading_by_a_secret_and_not_by_the_name() {
        let script = Script::default();
        let field = |kind: &str| json!({ "kind": kind });
        *script.page.lock().unwrap() = Some(json!({
            "origin": "https://app.acme.example",
            "fields": [field("text"), field("password")], "presses": [],
        }));
        let view = script
            .view(Place::of(&crate::enrolled::tests::acme()))
            .await
            .unwrap();
        let values = || Values {
            origins: vec![],
            name: "me@example.org",
            password: Some("canary"),
            code: None,
        };
        let name = Form {
            name: Some(0),
            ..Form::default()
        };
        view.read_sign_in().await.unwrap();
        view.fill(&name, &values()).await.unwrap();
        view.read_sign_in().await.unwrap();
        let password = Form {
            password: Some(1),
            ..Form::default()
        };
        view.fill(&password, &values()).await.unwrap();
        assert!(view.read_sign_in().await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_password_that_failed_rests_and_another_does_not() {
        let signings = Signings::default();
        let (old, new) = (Digest::of(b"old"), Digest::of(b"new"));
        let with = Some(vec![old]);
        let at = Instant::now();
        signings
            .failed
            .lock()
            .unwrap()
            .push((old, with.clone(), at));
        assert!(signings.rests(&old, &with) && !signings.rests(&new, &with));
        assert!(
            !signings.rests(&old, &Some(vec![old, new])),
            "a code was added"
        );
        assert!(signings.rests(&old, &None), "what is stored is not known");
        tokio::time::advance(REST).await;
        assert!(!signings.rests(&old, &with));
    }

    /// mecha does not get a password that has just failed, and the owner,
    /// who is looking at the page, does.
    #[tokio::test]
    async fn a_password_that_failed_rests_from_mecha_and_not_from_the_owner() {
        let tmp = tempfile::tempdir().unwrap();
        let key = crate::seal::Key::from_bytes(&[1; 32]).unwrap();
        let store = crate::store::Store::open(&tmp.path().join("v"), key).unwrap();
        let entry = serde_json::from_value(json!({
            "handle": "acme/password", "username": "me@example.org",
            "origins": ["https://login.acme.example"], "uses": [], "hops": [], "carried": null,
        }));
        let secret = Secret::new(b"canary".to_vec()).unwrap();
        let entry = store.add(entry.unwrap(), secret, 1).unwrap();
        let listed = crate::service::listed_only();
        store.approve(&entry.handle, &listed, 1).unwrap();
        let service = Service::new(store, 501).unwrap();
        let site = crate::enrolled::tests::acme();
        let form = Form {
            password: Some(0),
            ..Form::default()
        };
        assert!(service.login(&site, &form, false).is_ok());
        let failed = (entry.binding(), service.stored(&site), Instant::now());
        service.signings.failed.lock().unwrap().push(failed);
        let why = service.login(&site, &form, false).err();
        assert!(why.unwrap().contains("not tried again yet"));
        let owners = service.login(&site, &form, true).unwrap();
        assert_eq!(owners.password.unwrap().expose(), b"canary");
    }

    /// A link is followed to the sign-in, and once a secret is typed a page
    /// with nothing to fill in is not pressed on: it may be the account.
    #[tokio::test(start_paused = true)]
    async fn nothing_is_pressed_where_the_owner_may_be_signed_in() {
        let script = Script::default();
        let page = |document: &str, fields: serde_json::Value| {
            Some(json!({
                "document": document, "title": document, "origin": "https://login.acme.example",
                "fields": fields, "presses": ["Delete everything"],
            }))
        };
        *script.page.lock().unwrap() = page("start", json!([]));
        let mut attempt = attempt(&script).await;
        let Next::Choose(start) = attempt.begin().await else {
            panic!("a page with a link is asked about");
        };
        let press = Form {
            press: Some(0),
            ..Form::default()
        };
        let moves_on = |to| async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            *script.page.lock().unwrap() = to;
        };
        let pressed = || {
            let all = script.was_asked("Runtime.callFunctionOn");
            all.len()
        };
        let form = page("form", json!([{ "kind": "password" }]));
        let login = login();
        let (next, ()) = tokio::join!(attempt.choose(&start, &press, &login), moves_on(form));
        let Next::Choose(asks) = next else {
            panic!("the form it leads to is asked about");
        };
        assert_eq!(pressed(), 1);
        let password = Form {
            password: Some(0),
            press: Some(0),
            ..Form::default()
        };
        let account = page("account", json!([]));
        let (next, ()) = tokio::join!(attempt.choose(&asks, &password, &login), moves_on(account));
        assert!(
            matches!(next, Next::Owner(_)),
            "it asked what to press there"
        );
        let before = pressed();
        assert!(matches!(
            attempt.choose(&start, &press, &login).await,
            Next::Owner(_)
        ));
        assert_eq!(pressed(), before);
    }

    /// A site that hangs is an answer, before the client stops waiting.
    #[tokio::test(start_paused = true)]
    async fn a_step_ends_while_the_asker_still_waits() {
        let began = Instant::now();
        let next = in_time(began, std::future::pending()).await;
        assert!(matches!(next, Next::Owner(why) if why.contains("too long")));
        assert!(began.elapsed() + Duration::from_secs(30) < crate::client::SIGNING);
    }
}
