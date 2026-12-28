//! Signing in to an enrolled site with nobody there (docs/BROWSER-DESIGN.md
//! §5): the vault opens the site, says what its page asks for, is told
//! which field is which, fills them, and says whether the site then shows
//! the enrolled account.
//!
//! A pass chooses fields. Only the harness may answer a request for mail.
//! The site states which value fits. The vault checks it again because a
//! link opens a page inside the owner's session. A failed account check
//! closes that session before the next visit.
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

use crate::enrolled::{Site, Wants};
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
    Choose {
        turn: String,
        reading: Reading,
        #[serde(default)]
        passwordless: bool,
    },
    Emailed {
        turn: String,
        since: u64,
        to: String,
        from: String,
        wants: Wants,
    },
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
    Emailed(Reading, Form),
    Owner(String),
}

/// One site, open and being signed in to.
pub(crate) struct Attempt {
    view: View,
    steps: usize,
    password_given: bool,
    code_given: bool,
    pub(crate) link: bool,
    pub(crate) emailed: bool,
}

impl Attempt {
    pub(crate) fn of(view: View) -> Attempt {
        Attempt {
            view,
            steps: 0,
            password_given: false,
            code_given: false,
            link: false,
            emailed: false,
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
        if self.emailed {
            return self.after_mail().await;
        }
        let until = Instant::now() + NEXT;
        let mut last = None;
        while Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(300)).await;
            if self.view.signed_in().await.unwrap_or(false) {
                return Next::SignedIn;
            }
            let now = self.view.read_sign_in().await.ok();
            if self.link
                && now.as_ref().is_some_and(|r| r.fields.is_empty())
                && self.view.asks_for_mail()
            {
                return Next::Emailed(before.clone(), Form::default());
            }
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

    pub(crate) async fn open_mail(&mut self, link: &str) -> Next {
        self.emailed = true;
        if self.view.open_link(link).await.is_err() {
            return Next::Owner("the emailed link did not open".into());
        }
        self.after_mail().await
    }

    // After mail only the account check is read. Even a redirect can
    // repeat a ticket in the next document.
    async fn after_mail(&self) -> Next {
        let until = Instant::now() + NEXT;
        while Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(300)).await;
            if self.view.signed_in().await.unwrap_or(false) {
                return Next::SignedIn;
            }
        }
        self.settle("the emailed sign-in did not finish").await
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
    waiting: Option<Form>,
}

/// The sign-in there is, one at a time.
#[derive(Default, Clone)]
pub(crate) struct Signings {
    one: Arc<tokio::sync::Mutex<Option<Held>>>,
    /// The entries whose value did not sign in, with what, and when.
    failed: Arc<std::sync::Mutex<Vec<(Digest, Stored, Instant)>>>,
    mail: Arc<std::sync::Mutex<Mail>>,
    /// The site open to be read. Here because it stands in the owner's way as
    /// a sign-in does, and gives way with it.
    pub(crate) readings: crate::reading::Readings,
}

#[derive(Default)]
struct Mail {
    asked: Vec<(String, Instant)>,
    spent: Vec<(String, Digest, Instant)>,
}

impl Mail {
    fn begin(&mut self, site: &str) -> bool {
        self.asked.retain(|(_, at)| at.elapsed() < REST);
        if self.asked.iter().filter(|(name, _)| name == site).count() >= 3 {
            return false;
        }
        self.asked.push((site.into(), Instant::now()));
        true
    }

    fn spend(&mut self, site: &str, value: &Secret) -> bool {
        self.spent.retain(|(_, _, at)| at.elapsed() < REST);
        let mark = Digest::of(value.expose());
        if self
            .spent
            .iter()
            .any(|(name, d, _)| name == site && *d == mark)
        {
            return false;
        }
        self.spent.push((site.into(), mark, Instant::now()));
        true
    }
}

impl Signings {
    fn mail(&self) -> std::sync::MutexGuard<'_, Mail> {
        self.mail.lock().unwrap_or_else(|e| e.into_inner())
    }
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
        if let Some(name) = &site.login {
            if form.password.is_some() {
                return Err("this site signs in without a password".into());
            }
            return Ok(Login {
                name: name.clone(),
                origins: std::iter::once(site.start.to_string())
                    .chain(site.hosts.iter().filter_map(|host| match host {
                        crate::HostPattern::Exact(h) => Some(format!("https://{h}")),
                        _ => None,
                    }))
                    .collect(),
                password: None,
                code: None,
                entries: Vec::new(),
            });
        }
        let handle = site.signs_in_with().map_err(|e| words(&e))?;
        let (mut login, handle, approved) = self.with_store(|store, definitions, _| {
            let approved =
                crate::service::approved_for(definitions, &handle).map_err(|e| words(&e))?;
            let entry = store.usable(&handle, &approved).map_err(|e| words(&e))?;
            let name = entry.username.clone().unwrap_or(site.account.clone());
            if site.emailed.is_some() && !crate::enrolled::address(&name) {
                return Err("the login must be an email address".into());
            }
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
        let mut form = view.read_sign_in().await.map_err(words)?.by_its_marks();
        if site.login.is_some() {
            form.password = None;
        }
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
        let mut attempt = match opener(Visit::of(&site)).await {
            Ok(view) => Attempt::of(view),
            Err(e) => {
                let why = format!("the site did not open: {e:#}");
                return Response::SignIn {
                    step: Step::Owner { why },
                };
            }
        };
        attempt.link = matches!(
            site.emailed.as_ref().map(|m| &m.wants),
            Some(Wants::Link { .. })
        );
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
        let next = self.chosen(&mut held, form).await;
        self.keep(&mut slot, held.tried, held.site, held.attempt, next)
            .await
    }

    async fn chosen(&self, held: &mut Held, form: &Form) -> Next {
        if held.waiting.is_some() {
            return Next::Owner("the sign-in is waiting for mail".into());
        }
        if let Err(why) = held.attempt.may_give(form) {
            return Next::Owner(why);
        }
        if form.code.is_some()
            && matches!(
                held.site.emailed.as_ref().map(|m| &m.wants),
                Some(Wants::Code { .. })
            )
        {
            let Ok(seed) = Handle::new(&held.site.name, Kind::TotpSeed) else {
                return Next::Owner("unknown site".into());
            };
            if matches!(
                self.with_store(|s, _, _| s.get(&seed)),
                Err(crate::Refusal::NoSuchEntry(_))
            ) {
                return Next::Emailed(held.reading.clone(), form.clone());
            }
        }
        if held.site.emailed.is_some()
            && held.attempt.view.pressed().is_none()
            && *form != Form::default()
            && !self.signings.mail().begin(&held.site.name)
        {
            return Next::Owner(
                "this site has had three sign-ins in an hour that may each have sent an email"
                    .into(),
            );
        }
        let login = match self.login(&held.site, form, false) {
            Ok(mut login) if form.code.is_some() => {
                self.add_code(&held.site, &mut login).await.map(|()| login)
            }
            login => login,
        };
        if let Ok(login) = &login {
            held.tried.taken.extend(&login.entries);
        }
        match login {
            Ok(login) => {
                let next = held.attempt.choose(&held.reading, form, &login);
                in_time(Instant::now(), next).await
            }
            Err(why) => Next::Owner(why),
        }
    }

    pub(crate) async fn emailed(&self, turn: &str, secret: Option<&Secret>) -> Response {
        let Ok(mut slot) = self.signings.one.try_lock() else {
            return busy();
        };
        let Some(mut held) = slot.take_if(|h| h.turn == turn && h.waiting.is_some()) else {
            return Response::refused(
                RefusalKind::NotWhatWasShown,
                "no sign-in is waiting for that value",
            );
        };
        let next = in_time(Instant::now(), self.use_mail(&mut held, secret)).await;
        self.keep(&mut slot, held.tried, held.site, held.attempt, next)
            .await
    }

    async fn use_mail(&self, held: &mut Held, secret: Option<&Secret>) -> Next {
        let Some((value, mail)) = secret.zip(held.site.emailed.as_ref()) else {
            return Next::Owner("there is no emailed value for this site".into());
        };
        let text = std::str::from_utf8(value.expose()).unwrap_or_default();
        if !mail.wants.accepts(text) {
            return Next::Owner("the emailed value does not fit the site's rule".into());
        }
        let since = held.attempt.view.pressed();
        let current = self.with_store(|store, _, now| {
            since.is_some_and(|asked| now >= asked && now - asked < 100)
                && store.sites().is_ok_and(|sites| sites.contains(&held.site))
        });
        if !current || held.tried.stored.is_none() || self.stored(&held.site) != held.tried.stored {
            return Next::Owner("the request expired or the site changed".into());
        }
        if !self.signings.mail().spend(&held.site.name, value) {
            return Next::Owner("that emailed value was already used".into());
        }
        let attempt = &mut held.attempt;
        match &mail.wants {
            Wants::Code { .. } => {
                let form = held.waiting.take().expect("a waiting turn");
                let mut login = match self.login(&held.site, &form, false) {
                    Ok(login) => login,
                    Err(why) => return Next::Owner(why),
                };
                login.code = Some(Zeroizing::new(text.to_owned()));
                held.tried.taken.extend(&login.entries);
                attempt.emailed = true;
                attempt.choose(&held.reading, &form, &login).await
            }
            Wants::Link { .. } => attempt.open_mail(text).await,
        }
    }

    async fn keep(
        &self,
        slot: &mut Option<Held>,
        tried: Tried,
        site: Site,
        attempt: Attempt,
        next: Next,
    ) -> Response {
        let waiting = match &next {
            Next::Emailed(_, form) => Some(form.clone()),
            _ => None,
        };
        let step = match next {
            Next::Choose(reading) | Next::Emailed(reading, _) => {
                let pending = crate::page::a_token().and_then(|turn| {
                    let step = if waiting.is_some() {
                        let since = attempt
                            .view
                            .pressed()
                            .ok_or("the vault did not request an email")?;
                        let mail = site.emailed.as_ref().ok_or("no email rule is signed")?;
                        let login = self.login(&site, &Form::default(), false)?;
                        Step::Emailed {
                            turn: turn.clone(),
                            since,
                            to: login.name,
                            from: mail.from.clone(),
                            wants: mail.wants.clone(),
                        }
                    } else {
                        Step::Choose {
                            turn: turn.clone(),
                            reading: reading.clone(),
                            passwordless: site.login.is_some(),
                        }
                    };
                    Ok((turn, step))
                });
                match pending {
                    Ok((turn, step)) => {
                        self.forget_in_time(turn.clone());
                        *slot = Some(Held {
                            tried,
                            turn,
                            site,
                            attempt,
                            reading,
                            waiting,
                        });
                        return Response::SignIn { step };
                    }
                    Err(why) => Step::Owner { why },
                }
            }
            Next::SignedIn => Step::SignedIn,
            Next::Owner(why) => Step::Owner { why },
        };
        if matches!(step, Step::Owner { .. }) {
            self.signings.failed(tried, &attempt);
        }
        // What it is signed in to is written down as it closes, so one that
        // did not close is not said to be signed in.
        let emailed = attempt.emailed;
        let step = match (attempt.end().await, step) {
            (Err(e), Step::SignedIn) => Step::Owner {
                why: format!("the site did not close cleanly: {e:#}"),
            },
            (_, step) => step,
        };
        if emailed && !matches!(step, Step::SignedIn) {
            let cleared = match self.site_forgetter() {
                Some(forget) => forget(site.name).await.is_ok(),
                None => false,
            };
            let why = if cleared {
                "the emailed sign-in did not confirm your account, so the site's session was cleared"
            } else {
                "the emailed sign-in did not confirm your account and the session could not be cleared. Sign out by hand"
            };
            return Response::SignIn {
                step: Step::Owner { why: why.into() },
            };
        }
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

    #[test]
    fn the_harness_reads_this_mail_step() {
        let step = Step::Emailed {
            turn: "one".into(),
            since: 123,
            to: "owner@acme.example".into(),
            from: "send@acme.example".into(),
            wants: Wants::Code {
                length: 6,
                digits: true,
            },
        };
        assert_eq!(
            serde_json::to_string(&step).unwrap(),
            r#"{"at":"emailed","turn":"one","since":123,"to":"owner@acme.example","from":"send@acme.example","wants":{"kind":"code","length":6,"digits":true}}"#
        );
        assert!(CHOICE > Duration::from_secs(100));
    }

    fn service(
        script: &Script,
        dir: &std::path::Path,
        password: bool,
        link: bool,
    ) -> (Service, Arc<std::sync::atomic::AtomicBool>) {
        let mut site = crate::enrolled::tests::acme();
        let login = "owner@acme.example";
        let wants = if link {
            Wants::Link {
                host: "app.acme.example".into(),
                path: "/in".into(),
            }
        } else {
            Wants::Code {
                length: 6,
                digits: true,
            }
        };
        site.emailed = Some(crate::enrolled::Emailed {
            from: "send@acme.example".into(),
            wants,
        });
        let key = crate::Key::from_bytes(&[1; 32]).unwrap();
        let store = crate::Store::open(&dir.join("store"), key).unwrap();
        if password {
            let entry = crate::NewEntry {
                handle: site.signs_in_with().unwrap(),
                username: Some(login.into()),
                origins: vec![site.start.clone()],
                uses: vec![],
                hops: vec![],
                carried: None,
            };
            let entry = store
                .add(entry, Secret::new(b"pass".to_vec()).unwrap(), 1)
                .unwrap();
            store
                .approve(&entry.handle, &crate::service::listed_only(), 1)
                .unwrap();
        } else {
            site.login = Some(login.into());
        }
        store.enrol_site(site, None).unwrap();
        let script = script.clone();
        let erased = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = erased.clone();
        let closed = script.closed.clone();
        let door = crate::page::Door::at("https://vault.acme.example:444")
            .unwrap()
            .opening(Arc::new(move |visit| {
                let script = script.clone();
                Box::pin(async move { script.view(visit.place).await })
            }))
            .forgetting(Arc::new(move |name| {
                assert_eq!(name, "acme");
                assert!(closed.load(std::sync::atomic::Ordering::SeqCst));
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                Box::pin(async { Ok(()) })
            }));
        (
            Service::new(store, 501).unwrap().door(Arc::new(door)),
            erased,
        )
    }

    fn page(script: &Script, doc: &str, kinds: &[&str], mail: bool) {
        let fields: Vec<_> = kinds.iter().map(|kind| json!({"kind":kind})).collect();
        *script.page.lock().unwrap() = Some(
            json!({"document":doc,"title":doc,"origin":"https://app.acme.example","fields":fields,"presses":["Next"],"mail":mail}),
        );
    }

    fn choice(answer: Response, without: bool) -> String {
        let Response::SignIn {
            step: Step::Choose {
                turn, passwordless, ..
            },
        } = answer
        else {
            panic!("{answer:?}")
        };
        assert_eq!(passwordless, without);
        turn
    }

    async fn asked(service: &Service, script: &Script, password: bool, link: bool) -> String {
        page(
            script,
            "start",
            if password {
                &["email", "password"]
            } else {
                &["email"]
            },
            false,
        );
        let turn = choice(service.sign_in("acme").await, !password);
        let secret = Secret::new(b"918372".to_vec()).unwrap();
        assert!(matches!(
            service.emailed(&turn, Some(&secret)).await,
            Response::Refused { .. }
        ));
        let form = Form {
            name: Some(0),
            password: password.then_some(1),
            code: None,
            press: Some(0),
        };
        let before = crate::service::unix_now();
        let (mut answer, ()) = tokio::join!(service.sign_in_with(&turn, &form), async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            page(script, "next", if link { &[] } else { &["text"] }, link);
        });
        if !link {
            let turn = choice(answer, !password);
            let form = Form {
                code: Some(0),
                press: Some(0),
                ..Form::default()
            };
            answer = service.sign_in_with(&turn, &form).await;
        }
        let Response::SignIn {
            step:
                Step::Emailed {
                    turn,
                    since,
                    to,
                    from,
                    wants,
                },
        } = answer
        else {
            panic!("{answer:?}")
        };
        assert!(since >= before && since <= crate::service::unix_now());
        assert_eq!(to, "owner@acme.example");
        assert_eq!(from, "send@acme.example");
        assert_eq!(matches!(wants, Wants::Link { .. }), link);
        turn
    }

    #[tokio::test(start_paused = true)]
    async fn a_stored_seed_always_wins_over_mail() {
        let tmp = tempfile::tempdir().unwrap();
        let script = Script::default();
        let (service, _) = service(&script, tmp.path(), true, false);
        let entry = crate::NewEntry {
            handle: Handle::new("acme", Kind::TotpSeed).unwrap(),
            username: Some("owner@acme.example".into()),
            origins: vec![crate::enrolled::tests::acme().start],
            uses: vec![],
            hops: vec![],
            carried: None,
        };
        service.with_store(|store, _, now| {
            let seed = Secret::new(b"GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".to_vec()).unwrap();
            store.add(entry.clone(), seed, now).unwrap();
            store
                .approve(&entry.handle, &crate::service::listed_only(), now)
                .unwrap();
        });
        page(&script, "code", &["text"], false);
        let turn = choice(service.sign_in("acme").await, false);
        let form = Form {
            code: Some(0),
            press: Some(0),
            ..Default::default()
        };
        script
            .signed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            service.sign_in_with(&turn, &form).await,
            Response::SignIn {
                step: Step::SignedIn
            }
        );
        assert_eq!(script.was_asked("Runtime.callFunctionOn").len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_password_actually_given_rests_after_mail_fails() {
        for typed in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let script = Script::default();
            let (service, _) = service(&script, tmp.path(), true, false);
            page(&script, "start", &["email", "password"], false);
            let turn = choice(service.sign_in("acme").await, false);
            let form = Form {
                name: Some(0),
                password: typed.then_some(1),
                press: Some(0),
                code: None,
            };
            let (answer, ()) = tokio::join!(service.sign_in_with(&turn, &form), async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                page(&script, "next", &["text"], false);
            });
            let turn = choice(answer, false);
            let form = Form {
                code: Some(0),
                press: Some(0),
                ..Form::default()
            };
            let Response::SignIn {
                step: Step::Emailed { turn, .. },
            } = service.sign_in_with(&turn, &form).await
            else {
                panic!()
            };
            let given = Secret::new(b"918372".to_vec()).unwrap();
            let answer = service.emailed(&turn, Some(&given)).await;
            assert!(matches!(
                answer,
                Response::SignIn {
                    step: Step::Owner { .. }
                }
            ));
            let site = service.with_store(|s, _, _| s.sites().unwrap().remove(0));
            let password = Form {
                password: Some(0),
                ..Form::default()
            };
            assert_eq!(service.login(&site, &password, false).is_err(), typed);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn emailed_codes_with_and_without_a_password_and_a_link() {
        use std::sync::atomic::Ordering::SeqCst;
        for (password, link) in [(true, false), (false, false), (false, true)] {
            let tmp = tempfile::tempdir().unwrap();
            let script = Script::default();
            let (service, erased) = service(&script, tmp.path(), password, link);
            let turn = asked(&service, &script, password, link).await;
            let value = if link {
                "https://app.acme.example/in?ticket=canary"
            } else {
                "918372"
            };
            let given = Secret::new(value.as_bytes().to_vec()).unwrap();
            let (answer, ()) = tokio::join!(service.emailed(&turn, Some(&given)), async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                script.signed.store(true, SeqCst);
            });
            assert_eq!(
                answer,
                Response::SignIn {
                    step: Step::SignedIn
                }
            );
            assert!(!erased.load(SeqCst));
            assert!(!format!("{answer:?}{given:?}").contains(value));
            let calls = script.was_asked(if link {
                "Page.navigate"
            } else {
                "Runtime.callFunctionOn"
            });
            assert_eq!(
                calls
                    .iter()
                    .filter(|p| p.to_string().contains(value))
                    .count(),
                1
            );
            assert!(matches!(
                service.emailed(&turn, Some(&given)).await,
                Response::Refused { .. }
            ));
            if !password {
                let read = service.read_site("acme").await;
                assert!(
                    matches!(
                        read,
                        Response::Read {
                            read: crate::reading::Read::Page { .. }
                        }
                    ),
                    "{read:?}"
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn no_request_no_value_and_a_failed_account_check_clears_the_session() {
        use std::sync::atomic::Ordering::SeqCst;
        for link in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let script = Script::default();
            let (service, erased) = service(&script, tmp.path(), false, link);
            if !link {
                page(&script, "code", &["text"], false);
                let turn = choice(service.sign_in("acme").await, true);
                let form = Form {
                    code: Some(0),
                    ..Form::default()
                };
                let refused = service.sign_in_with(&turn, &form).await;
                assert!(
                    matches!(refused,Response::SignIn{step:Step::Owner{why}} if why.contains("did not request"))
                );
            }
            let turn = asked(&service, &script, false, link).await;
            let bad = if link {
                "https://other.acme.example/in?ticket=canary"
            } else {
                "91837x"
            };
            let given = Secret::new(bad.as_bytes().to_vec()).unwrap();
            let answer = service.emailed(&turn, Some(&given)).await;
            assert!(!format!("{answer:?}").contains(bad));
            assert!(
                matches!(answer,Response::SignIn{step:Step::Owner{why}} if why.contains("rule"))
            );
            assert!(!erased.load(SeqCst));
            let turn = asked(&service, &script, false, link).await;
            let good = if link {
                "https://app.acme.example/in?ticket=canary"
            } else {
                "918372"
            };
            let given = Secret::new(good.as_bytes().to_vec()).unwrap();
            let answer = service.emailed(&turn, Some(&given)).await;
            assert!(
                matches!(answer,Response::SignIn{step:Step::Owner{why}} if why.contains("cleared"))
            );
            assert!(erased.load(SeqCst));
            let turn = asked(&service, &script, false, link).await;
            let again = service.emailed(&turn, Some(&given)).await;
            assert!(
                matches!(again,Response::SignIn{step:Step::Owner{why}} if why.contains("already used"))
            );
            page(&script, "start", &["email"], false);
            let turn = choice(service.sign_in("acme").await, true);
            let form = Form {
                name: Some(0),
                ..Form::default()
            };
            let fourth = service.sign_in_with(&turn, &form).await;
            assert!(
                matches!(fourth,Response::SignIn{step:Step::Owner{why}} if why.contains("three"))
            );
            tokio::time::advance(REST).await;
            assert!(service.signings.mail().begin("acme"));
        }
    }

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
