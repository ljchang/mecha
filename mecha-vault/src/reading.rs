//! Reading an enrolled site with nobody there (docs/BROWSER-DESIGN.md §4,
//! §6): the vault opens it in a browser under the request rule, and
//! gives its pages as words to mecha, whose model says what to do next.
//!
//! - *The browser is not the one that signed in.* It starts with the rule on
//!   and nothing filled in, so no page that was given a secret is read.
//! - *A page that shows the stored password is not handed over*, and ends the
//!   reading.
//! - *The owner comes first, and at once.* The live view of a site stops a
//!   reading in the middle of an act, where a sign-in is waited for.
//! - *It ends by itself*: when nobody has asked for a while, and after a time
//!   whoever asks.
//! - *Every way out closes the browser* and does not kill it, as `signing.rs`
//!   has it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::proto::{RefusalKind, Response};
use crate::service::Service;
use crate::site::reads::{Refused, Row};
use crate::site::signin::Form;
use crate::site::view::{View, Visit};
use crate::site::Step;

mod question;

/// How long one act may take, under what the client waits with room for
/// closing the site.
const WORK: Duration = Duration::from_secs(80);
/// How long a model may think between two.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// How long a site is read at all.
const WHOLE: Duration = Duration::from_secs(30 * 60);

/// How long the slot is waited for before it is said to be taken.
const MOMENT: Duration = Duration::from_secs(1);

/// Where a reading is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Read {
    /// The page as it now is. `turn` names the reading. `refused` is what the
    /// site tried to send so far.
    Page {
        turn: String,
        page: String,
        refused: Vec<Refused>,
        held: Vec<Row>,
        failed: Vec<Row>,
        incomplete: bool,
    },
    /// The site does not show the enrolled account: sign in, and ask again.
    SignedOut,
    Waiting,
    Decided {
        message: String,
    },
    /// It is over, and why.
    Over {
        why: String,
    },
}

struct Open {
    password: bool,
    turn: String,
    view: View,
    site: crate::enrolled::Site,
    question: Option<question::Question>,
    asks: usize,
    declined: Vec<crate::Digest>,
    began: Instant,
    last: Instant,
}

/// Whose site is open, and how it is told to stop. Apart from the reading,
/// which is held for as long as an act takes.
type Now = Option<(String, CancellationToken)>;

/// The reading there is, one at a time.
#[derive(Default, Clone)]
pub(crate) struct Readings {
    one: Arc<tokio::sync::Mutex<Option<Open>>>,
    now: Arc<Mutex<Now>>,
}

impl Readings {
    fn now(&self) -> std::sync::MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The slot, once whoever has it for a moment has let go, as the watch in
    /// [`Readings::end_in_time`] does. `None` while an act is at work in it.
    async fn slot(&self) -> Option<tokio::sync::MutexGuard<'_, Option<Open>>> {
        tokio::time::timeout(MOMENT, self.one.lock()).await.ok()
    }

    /// Whether `site` is open to be read, or being opened.
    pub(crate) fn has(&self, site: &str) -> bool {
        self.now().as_ref().is_some_and(|(of, _)| of == site)
    }

    /// Stops a reading of `site`, in the middle of an act if it is in one,
    /// and waits until it is closed.
    pub(crate) async fn give_way(&self, site: &str) {
        let stop = {
            let now = self.now();
            let of = now.as_ref().filter(|(of, _)| of == site);
            of.map(|(_, stop)| stop.clone())
        };
        let Some(stop) = stop else { return };
        stop.cancel();
        let mut one = self.one.lock().await;
        // Between the two, the act may have ended it, and another begun.
        if !self.has(site) {
            return;
        }
        if let Some(open) = one.take() {
            self.close(open).await;
        }
    }

    /// Closes it, with the slot still held, so that the next waits.
    async fn close(&self, mut open: Open) {
        open.question.take();
        let _ = open.view.end().await;
        self.now().take();
    }

    /// Ends it once nobody has asked for [`IDLE`], or after [`WHOLE`].
    fn end_in_time(&self, turn: String) {
        let readings = self.clone();
        tokio::spawn(async move {
            loop {
                let until = {
                    let mut one = readings.one.lock().await;
                    let Some(open) = one.as_mut().filter(|o| o.turn == turn) else {
                        return;
                    };
                    open.expire().await;
                    let idle = match &open.question {
                        Some(q) if open.waiting() => q.until,
                        _ => open.last + IDLE,
                    };
                    let until = idle.min(open.began + WHOLE).min(Instant::now() + IDLE);
                    if until <= Instant::now() {
                        if let Some(open) = one.take() {
                            readings.close(open).await;
                        }
                        return;
                    }
                    until
                };
                tokio::time::sleep_until(until).await;
            }
        });
    }
}

fn read(read: Read) -> Response {
    Response::Read { read }
}

fn over(why: impl Into<String>) -> Response {
    read(Read::Over { why: why.into() })
}

fn busy() -> Response {
    Response::refused(
        RefusalKind::Full,
        "the vault is already reading or signing in to a site",
    )
}

impl Service {
    /// Opens a site to be read and gives the page it starts at.
    pub(crate) async fn read_site(&self, name: &str) -> Response {
        let readings = &self.signings.readings;
        let Some(mut one) = readings.slot().await else {
            return busy();
        };
        if one.is_some() {
            return busy();
        }
        // Said before it is asked whether a sign-in is at work: a sign-in does
        // the two in the same order, so one of them always sees the other.
        let stop = CancellationToken::new();
        *readings.now() = Some((name.to_string(), stop.clone()));
        let answer = match self.signings.has(name) {
            true => busy(),
            false => self.open_to_read(&mut one, name, &stop).await,
        };
        if one.is_none() {
            readings.now().take();
        }
        answer
    }

    async fn open_to_read(
        &self,
        one: &mut Option<Open>,
        name: &str,
        stop: &CancellationToken,
    ) -> Response {
        let readings = &self.signings.readings;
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
        // As for signing in: nothing is opened that the owner has not approved.
        if let Err(why) = self.login(&site, &Form::default(), false) {
            return over(why);
        }
        let turn = match crate::page::a_token() {
            Ok(turn) => turn,
            Err(why) => return over(why),
        };
        let began = Instant::now();
        // Not given up on half way: what it opened has to be closed.
        let mut visit = Visit::reading(&site);
        let store = self.store.clone();
        let original = site.clone();
        visit.place.check = Some(Arc::new(move |text| {
            const UNREADABLE: &str = "the vault's store could not be read";
            const CHANGED: &str = "the site was changed or removed on the vault's page";
            let store = store.lock().map_err(|_| UNREADABLE)?;
            let password = original.signs_in_with().map_err(|_| UNREADABLE)?;
            let sites = store.sites().map_err(|_| UNREADABLE)?;
            let mut current = sites
                .into_iter()
                .find(|s| s.name == original.name)
                .ok_or(CHANGED)?;
            let kinds = std::mem::replace(&mut current.allowed, original.allowed.clone());
            if current != original {
                return Err(CHANGED);
            }
            // Removed with its site, it is a change; gone alone, it is unknown.
            // A site that signs in by email alone has none to look for.
            if original.login.is_none()
                && store.shown_in(&password, text).map_err(|_| UNREADABLE)?
            {
                return Err("the request could show the stored password, so it is not read");
            }
            Ok(kinds)
        }));
        let view = match opener(visit).await {
            Ok(view) => view,
            Err(e) => return over(format!("the site did not open: {e:#}")),
        };
        let open = Open {
            password: site.login.is_none(),
            turn,
            view,
            began,
            last: began,
            site,
            question: None,
            asks: 0,
            declined: vec![],
        };
        let looked = tokio::select! {
            _ = stop.cancelled() => Err(TAKEN.to_string()),
            looked = tokio::time::timeout_at(began + WORK, open.view.check()) => match looked {
                Ok(Ok(looked)) => Ok(looked),
                Ok(Err(e)) => Err(format!("the site stopped answering: {e:#}")),
                Err(_) => Err("the site took too long to answer".into()),
            },
        };
        match looked {
            Ok(None) => {
                readings.end_in_time(open.turn.clone());
                // What is left of the one wait the asker has.
                self.go_on(one, name, open, &Step::Read, stop, began + WORK)
                    .await
            }
            Ok(Some(_)) => {
                readings.close(open).await;
                read(Read::SignedOut)
            }
            Err(why) => {
                readings.close(open).await;
                over(why)
            }
        }
    }

    /// One act on the page of the reading `turn` was given for.
    pub(crate) async fn read_step(&self, turn: &str, step: &Step) -> Response {
        let readings = &self.signings.readings;
        if matches!(step, Step::Wait) {
            return readings.wait(turn).await;
        }
        let Some(mut one) = readings.slot().await else {
            return busy();
        };
        if let Some(open) = one.as_mut().filter(|o| o.turn == turn) {
            if Instant::now() >= open.began + WHOLE {
                readings.close(one.take().expect("open")).await;
                return over(ENDED);
            }
            open.expire().await;
            if let Step::Ask { request } = step {
                let Some(door) = self.door.clone() else {
                    return over(ENDED);
                };
                return open.ask(door, request);
            }
            open.question.take();
        }
        let now = readings.now().clone();
        let (Some(open), Some((name, stop))) = (one.take_if(|o| o.turn == turn), now) else {
            return over(ENDED);
        };
        let until = Instant::now() + WORK;
        self.go_on(&mut one, &name, open, step, &stop, until).await
    }

    pub(crate) async fn read_end(&self, turn: &str) -> Response {
        let readings = &self.signings.readings;
        let mut one = readings.one.lock().await;
        if let Some(open) = one.take_if(|o| o.turn == turn) {
            readings.close(open).await;
        }
        over("it was closed")
    }

    /// Does the act, and keeps the reading or closes it.
    async fn go_on(
        &self,
        slot: &mut Option<Open>,
        name: &str,
        mut open: Open,
        step: &Step,
        stop: &CancellationToken,
        until: Instant,
    ) -> Response {
        let done = tokio::select! {
            // Asked first, so that one told to stop does not begin.
            biased;
            _ = stop.cancelled() => Err(TAKEN),
            done = tokio::time::timeout_at(until.min(open.began+WHOLE), open.view.step(step)) => Ok(done),
        };
        let page = match done {
            Err(why) => Err(why.to_string()),
            // The page may come yet, and is there to be read again.
            Ok(Err(_)) => Ok("(not done: the site took too long to answer)".to_string()),
            Ok(Ok(Err(e))) => Ok(format!("(not done: {e:#})")),
            Ok(Ok(Ok(page))) => Ok(page),
        };
        // A rule that no longer holds is the end of it.
        let kept = page.and_then(|page| match open.view.refused() {
            Ok(refused) => Ok((page, refused)),
            Err(e) => Err(format!("{e:#}")),
        });
        // Everything that is handed over, and what a page tried to send is its
        // own words as much as what it shows.
        let kept = kept.and_then(|(page, refused)| {
            let mut all = zeroize::Zeroizing::new(page.clone());
            for held in &refused {
                for part in [&held.method, &held.host, &held.path] {
                    all.push('\n');
                    all.push_str(part);
                }
            }
            match if open.password {
                self.shows_the_password(name, &all)
            } else {
                Ok(false)
            } {
                Ok(false) => Ok((page, refused)),
                Ok(true) => Err("its page shows the stored password, so it is not read".into()),
                Err(why) => Err(format!("the page could not be checked: {why}")),
            }
        });
        match kept {
            Ok((page, refused)) => {
                let turn = open.turn.clone();
                open.last = Instant::now();
                let (held, failed, incomplete) =
                    open.view.reads.as_ref().expect("checked above").rows();
                *slot = Some(open);
                read(Read::Page {
                    turn,
                    page,
                    refused,
                    held,
                    failed,
                    incomplete,
                })
            }
            Err(why) => {
                self.signings.readings.close(open).await;
                over(why)
            }
        }
    }

    fn shows_the_password(&self, name: &str, page: &str) -> Result<bool, String> {
        let handle = crate::entry::Handle::new(name, crate::entry::Kind::Password);
        let handle = handle.map_err(|e| e.to_string())?;
        self.with_store(|store, _, _| store.shown_in(&handle, page))
            .map_err(|e| e.to_string())
    }
}

const TAKEN: &str = "the owner opened this site, and has it now";
const ENDED: &str = "that reading is over";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// mecha says these again (`mecha-core/src/tool/browse_site.rs`), with no
    /// crate edge to hold the two together. Its test has the same words.
    #[test]
    fn what_mecha_reads_and_asks_is_spelled_as_it_spells_it() {
        let page = Read::Page {
            turn: "t1".into(),
            page: "p".into(),
            held: vec![Row {
                id: "w1".into(),
                method: "POST".into(),
                host: "acme.example".into(),
                path: "/save".into(),
                size: 4,
            }],
            failed: vec![],
            incomplete: false,
            refused: vec![Refused {
                method: "POST".into(),
                host: "acme.example".into(),
                path: "/save".into(),
            }],
        };
        let held = json!({ "method": "POST", "host": "acme.example", "path": "/save" });
        for (read, said) in [
            (
                page,
                json!({ "at": "page", "turn": "t1", "page": "p", "refused": [held],"held":[{"id":"w1","method":"POST","host":"acme.example","path":"/save","size":4}],"failed":[],"incomplete":false }),
            ),
            (Read::Waiting, json!({"at":"waiting"})),
            (
                Read::Decided {
                    message: "sent once".into(),
                },
                json!({"at":"decided","message":"sent once"}),
            ),
            (Read::SignedOut, json!({ "at": "signed_out" })),
            (
                Read::Over { why: "w".into() },
                json!({ "at": "over", "why": "w" }),
            ),
        ] {
            assert_eq!(serde_json::to_value(read).unwrap(), said);
        }
        for step in [
            json!({"do":"ask","request":"w1"}),
            json!({"do":"wait"}),
            json!({ "do": "read" }),
            json!({ "do": "back" }),
            json!({ "do": "open", "address": "https://acme.example/" }),
            json!({ "do": "click", "reference": "e1" }),
            json!({ "do": "type", "reference": "e2", "text": "shoes", "submit": false }),
            json!({ "do": "choose", "reference": "e3", "option": "Two" }),
        ] {
            serde_json::from_value::<Step>(step).unwrap();
        }
    }
}
