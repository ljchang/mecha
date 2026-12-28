//! What a browser opened to *read* a signed-in site may send: a read or
//! what the owner signed (docs/BROWSER-DESIGN.md §6). Which hosts it may
//! reach is the proxy's (`view::Reach::policy`), but for the page itself. A
//! `GET` that acts is not told from one that reads, and goes.
//! Held on the request and not on the click, from every tab, frame and
//! worker, and from before the first of them loads.
//!
//! Each line here is a way it failed without an error when it was measured
//! (2026-12-27, beside a run with no rule, where the write arrived):
//!
//! - *Every target is attached to by its own parent's session.* A frame of
//!   another site's, and a shared worker, are not the page's to hold.
//! - *A response is replaced whole to carry [`NO_SOCKETS`].* `Fetch` never
//!   sees a socket, and a header added to a response that goes on is taken
//!   and has no effect.
//! - *A service worker never runs, and is not closed either.* One left by an
//!   earlier session starts from the profile, where nothing holds what it
//!   sends; one that is closed is started again. It is left waiting, and
//!   pages are told to go round it, or they would wait for it too.
//! - *The way out is shut before the browser is closed* (`View::end`).
//!   Closing lets that worker go, and its write arrived in 4 of 8 closings.
//! - *An event that was missed ends the reading.* Its request stays stopped,
//!   which from here looks like a slow site.
//!
//! WebTransport passes the policy, its address being `https:`. The wall is
//! what stops it: there is no route in it but the relay.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Mutex, MutexGuard};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::cdp::{Cdp, Event};
use super::request::{spellings, Allowed, Write};
use super::Step;
use crate::Digest;

pub(super) enum Decision {
    Ordinary,
    Hold,
    Stop,
    Continue,
}

/// Lets a page fetch and open no socket.
const NO_SOCKETS: &str = "connect-src http: https:";
/// The most kinds of request told of. A page chooses what it asks for.
const MOST: usize = 40;
/// The most of a path told.
const PATH: usize = 200;
const METHOD: usize = 20;

/// A request the site made and was refused: its method and where it was
/// going. Not what it carried, and not its search, which may be long.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Refused {
    pub method: String,
    pub host: String,
    pub path: String,
}

/// Only this row crosses to the driver. A failed request can never be resumed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub method: String,
    pub host: String,
    pub path: String,
    pub size: usize,
}

#[derive(Clone)]
pub(crate) struct Candidate {
    pub id: String,
    pub write: Write,
    paused: Option<(String, String)>,
    exchange: Option<Exchange>,
    /// It is a page's own next page, and that page answers nothing until it
    /// is let go or dropped.
    leaves: bool,
}

/// A call still to be made, and what it is given.
pub(super) type Asked = (&'static str, Value);

/// The kinds of request whose response is stopped too: what a page or a
/// worker is made from, `Other` being a worker's own script.
const ANSWERED: [&str; 3] = ["Document", "Script", "Other"];

/// A request and its answer: the network's own id, which a redirect keeps,
/// and the address, which it may change.
type Exchange = (String, String);

/// None for a request whose response is not stopped, since what looks like
/// its answer is a new request.
fn exchange(event: &Event) -> Option<Exchange> {
    let p = &event.params;
    ANSWERED.contains(&text(&p["resourceType"])).then(|| {
        (
            text(&p["networkId"]).into(),
            text(&p["request"]["url"]).into(),
        )
    })
}

impl Candidate {
    pub fn sendable(&self) -> bool {
        self.paused.is_some()
    }
    fn row(&self) -> Row {
        let w = &self.write;
        Row {
            id: self.id.clone(),
            // The page's own words, and listed at every reading.
            method: w.method.chars().take(METHOD).collect(),
            host: w.host.clone(),
            path: w.path.chars().take(PATH).collect(),
            size: w.body.len(),
        }
    }
    pub fn digest(&self, site: Digest, turn: &str, question: &str) -> Digest {
        let w = &self.write;
        let record = (
            "mecha-vault request v1",
            site,
            turn,
            question,
            &self.id,
            &self.paused,
            &w.method,
            &w.address,
            &w.content_type,
            Digest::of(w.body.as_bytes()),
        );
        Digest::of(&serde_json::to_vec(&record).expect("request fields"))
    }

    pub async fn settle(self, cdp: &Cdp, send: bool) -> Result<()> {
        if let Some((session, id)) = self.paused {
            let id = Value::String(id);
            if send {
                go_on(cdp, Some(&session), &id).await
            } else {
                stop(cdp, Some(&session), &id).await
            }
        } else {
            anyhow::ensure!(!send, "that request has already failed");
            Ok(())
        }
    }
}

#[derive(Default)]
struct Writes {
    active: bool,
    held: Vec<Candidate>,
    failed: Vec<Candidate>,
    w: usize,
    r: usize,
    incomplete: bool,
    /// Writes let go and not answered yet, each good for one answer.
    gone: HashSet<Exchange>,
}

pub(super) struct Acting<'a>(&'a Reads);
impl Drop for Acting<'_> {
    fn drop(&mut self) {
        locked(&self.0.writes).active = false;
    }
}

/// The kinds allowed now, or why the reading must end.
pub(crate) type Check =
    std::sync::Arc<dyn Fn(&str) -> Result<Vec<Allowed>, &'static str> + Send + Sync>;

#[derive(Default)]
pub struct Reads {
    writes: Mutex<Writes>,
    holding: tokio::sync::Notify,
    /// The step led to a page that is not the site's.
    off: std::sync::atomic::AtomicBool,
    check: Option<Check>,

    refused: Mutex<BTreeSet<Refused>>,
    /// The sessions of frames that have one of their own.
    frames: Mutex<HashSet<String>>,
    broken: Mutex<Option<&'static str>>,
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

impl Reads {
    pub(super) fn checking(check: Option<Check>) -> Self {
        Self {
            check,
            ..Self::default()
        }
    }

    pub(super) fn acting(&self, step: &Step) -> Acting<'_> {
        self.led_off();
        locked(&self.writes).active = matches!(
            step,
            Step::Click { .. } | Step::Choose { .. } | Step::Type { submit: true, .. }
        );
        Acting(self)
    }

    pub(crate) fn rows(&self) -> (Vec<Row>, Vec<Row>, bool) {
        let mut all = locked(&self.writes);
        (
            all.held.iter().map(Candidate::row).collect(),
            all.failed.iter().map(Candidate::row).collect(),
            std::mem::take(&mut all.incomplete),
        )
    }

    pub(crate) fn candidate(&self, id: &str) -> Option<Candidate> {
        let all = locked(&self.writes);
        all.held
            .iter()
            .chain(&all.failed)
            .find(|c| c.id == id)
            .cloned()
    }

    pub(crate) fn take(&self, id: &str) -> Option<Candidate> {
        let mut all = locked(&self.writes);
        let at = all.held.iter().position(|c| c.id == id)?;
        let taken = all.held.remove(at);
        all.gone.extend(taken.exchange.clone());
        Some(taken)
    }

    pub(super) fn led_off(&self) -> bool {
        self.off.swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether the next page of the tab of `session` is held.
    pub(super) fn holds(&self, session: &str) -> bool {
        let all = locked(&self.writes);
        let mut leaving = all.held.iter().filter(|c| c.leaves);
        leaving.any(|c| c.paused.as_ref().is_some_and(|(on, _)| on == session))
    }

    /// Returns once a page's own next page is held.
    pub(super) async fn leaving(&self) {
        while !locked(&self.writes).held.iter().any(|c| c.leaves) {
            self.holding.notified().await;
        }
    }

    /// Drops what is held, and says whose next page that was.
    pub(super) async fn clear(&self, cdp: &Cdp) -> Vec<String> {
        let pending = std::mem::take(&mut locked(&self.writes).held);
        let left = pending.iter().filter(|c| c.leaves);
        let left = left.filter_map(|c| c.paused.as_ref().map(|(session, _)| session.clone()));
        let left = left.collect();
        futures::future::join_all(pending.into_iter().map(|c| c.settle(cdp, false))).await;
        left
    }

    // Decided in event order, before spawning the task that answers Chrome.
    // A late task must not put a request under a later click.
    pub(super) fn decide(&self, event: &Event, may_open: bool) -> Decision {
        let p = &event.params;
        let request = &p["request"];
        let method = text(&request["method"]);
        if matches!(method, "GET" | "HEAD") {
            return Decision::Ordinary;
        }
        // An answer is one only to a write that was let go. Chrome may put a
        // redirect's status on the request the redirect makes, and that one
        // is a new write.
        let answered = p["responseErrorReason"].is_string() || p["responseStatusCode"].is_u64();
        if answered && exchange(event).is_some_and(|e| locked(&self.writes).gone.remove(&e)) {
            return Decision::Ordinary;
        }
        let address = text(&request["url"]);
        let write = Write::read(request);
        let mut inspect = spellings(address);
        inspect.push('\n');
        inspect.push_str(method);
        if let Some(w) = &write {
            inspect.push('\n');
            inspect.push_str(&spellings(&w.body));
            inspect.push('\n');
            inspect.push_str(&w.content_type);
        }
        let allowed = match &self.check {
            Some(check) => match check(&inspect) {
                Err(why) => {
                    *locked(&self.broken) = Some(why);
                    return Decision::Stop;
                }
                Ok(kinds) => kinds,
            },
            None => Vec::new(),
        };
        let Some(write) = write else {
            locked(&self.writes).incomplete = true;
            return Decision::Stop;
        };
        if !may_open {
            self.refuse(method, address);
            return Decision::Stop;
        }
        let kind = write.kind().ok();
        if self.whole().is_err() {
            return Decision::Stop;
        }
        if kind.as_ref().is_some_and(|k| allowed.contains(k)) {
            locked(&self.writes).gone.extend(exchange(event));
            return Decision::Continue;
        }
        let mut all = locked(&self.writes);
        if all.active && all.held.len() < 5 {
            if let (Some(session), Some(id)) = (&event.session, p["requestId"].as_str()) {
                all.w += 1;
                let id_for_driver = format!("w{}", all.w);
                all.held.push(Candidate {
                    id: id_for_driver,
                    write,
                    paused: Some((session.clone(), id.into())),
                    exchange: exchange(event),
                    leaves: p["resourceType"] == "Document",
                });
                self.holding.notify_one();
                return Decision::Hold;
            }
        }
        self.refuse(method, address);
        all.failed.retain(|old| match &kind {
            Some(k) => old.write.kind().as_ref().ok() != Some(k),
            None => old.write.refused_key() != write.refused_key(),
        });
        if all.failed.len() == 20 {
            all.failed.remove(0);
        }
        all.r += 1;
        let id = format!("r{}", all.r);
        all.failed.push(Candidate {
            id,
            write,
            paused: None,
            exchange: exchange(event),
            leaves: false,
        });
        Decision::Stop
    }

    /// What was refused so far.
    pub fn refused(&self) -> Vec<Refused> {
        locked(&self.refused).iter().cloned().collect()
    }

    /// An error once the rule can no longer be held.
    pub fn whole(&self) -> Result<()> {
        match *locked(&self.broken) {
            Some(why) => bail!("{why}"),
            None => Ok(()),
        }
    }

    pub(super) fn missed(&self) {
        *locked(&self.broken) = Some("the site asked for more at once than could be followed");
    }

    /// Whether `session` is a frame's.
    pub(super) fn is_frame(&self, session: &str) -> bool {
        locked(&self.frames).contains(session)
    }

    pub(super) fn gone(&self, session: &str) {
        locked(&self.frames).remove(session);
    }

    /// Puts what was attached to under the rule, while it waits to run.
    /// None is one that must not, and an error one that is out of reach.
    /// Otherwise what is still to be asked of it, in this order, before it
    /// runs.
    pub(super) async fn hold(
        &self,
        cdp: &Cdp,
        session: &str,
        kind: &str,
    ) -> Result<Option<Vec<Asked>>> {
        if kind == "service_worker" {
            return Ok(None);
        }
        if kind == "iframe" {
            locked(&self.frames).insert(session.to_string());
        }
        let on = Some(session);
        cdp.call(
            on,
            "Target.setAutoAttach",
            json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
        )
        .await?;
        // What a page fetches is not replaced: it can be endless.
        let mut patterns = vec![json!({"urlPattern": "*"})];
        patterns.extend(
            ANSWERED.map(
                |of| json!({"urlPattern": "*", "requestStage": "Response", "resourceType": of}),
            ),
        );
        match cdp
            .call(on, "Fetch.enable", json!({"patterns": patterns}))
            .await
        {
            Ok(_) => {}
            // A dedicated worker has none of its own: its page's holds it.
            Err(e) if kind == "worker" && e.to_string().contains("wasn't found") => {}
            Err(e) => return Err(e),
        }
        // The second is without effect, and without a word, but for the first.
        Ok(Some(match kind {
            "page" | "iframe" => vec![
                ("Network.enable", json!({})),
                ("Network.setBypassServiceWorker", json!({"bypass": true})),
            ],
            _ => vec![],
        }))
    }

    /// Answers one paused request or response. `may_open` is whether a main
    /// page may load from its address; `framed`, that it is not one.
    pub(super) async fn answer(
        &self,
        cdp: &Cdp,
        event: &Event,
        framed: bool,
        may_open: bool,
        decision: Decision,
    ) -> Result<()> {
        let on = event.session.as_deref();
        let params = &event.params;
        let id = &params["requestId"];
        match decision {
            Decision::Hold => return Ok(()),
            Decision::Stop => return stop(cdp, on, id).await,
            Decision::Continue => return go_on(cdp, on, id).await,
            Decision::Ordinary => {}
        }
        if params["responseErrorReason"].is_string() {
            return go_on(cdp, on, id).await;
        }
        if let Some(status) = params["responseStatusCode"].as_u64() {
            // A redirect is not a page, and where it leads is asked for anew.
            if (300..400).contains(&status) {
                return go_on(cdp, on, id).await;
            }
            return match replaced(cdp, event, status).await {
                Ok(()) => Ok(()),
                Err(_) => stop(cdp, on, id).await,
            };
        }
        if params["resourceType"] == "Document" && !framed && !may_open {
            self.off.store(true, std::sync::atomic::Ordering::SeqCst);
            return stop(cdp, on, id).await;
        }
        go_on(cdp, on, id).await
    }

    fn refuse(&self, method: &str, url: &str) {
        let url = reqwest::Url::parse(url).ok();
        let host = url.as_ref().and_then(|u| u.host_str()).unwrap_or_default();
        let path = url.as_ref().map(|u| u.path()).unwrap_or_default();
        let mut refused = locked(&self.refused);
        if refused.len() < MOST {
            refused.insert(Refused {
                method: method.chars().take(METHOD).collect(),
                host: host.to_string(),
                path: path.chars().take(PATH).collect(),
            });
        }
    }
}

async fn go_on(cdp: &Cdp, on: Option<&str>, id: &Value) -> Result<()> {
    cdp.call(on, "Fetch.continueRequest", json!({"requestId": id}))
        .await
        .map(drop)
}

/// Given up and not failed: the page there was stays.
async fn stop(cdp: &Cdp, on: Option<&str>, id: &Value) -> Result<()> {
    let why = json!({"requestId": id, "errorReason": "Aborted"});
    cdp.call(on, "Fetch.failRequest", why).await.map(drop)
}

/// The response again, whole, with the policy on it.
async fn replaced(cdp: &Cdp, event: &Event, status: u64) -> Result<()> {
    use base64::Engine;
    let on = event.session.as_deref();
    let id = &event.params["requestId"];
    let body = cdp
        .call(on, "Fetch.getResponseBody", json!({"requestId": id}))
        .await?;
    let said = text(&body["body"]);
    let body = match body["base64Encoded"] == json!(true) {
        true => said.to_string(),
        false => base64::engine::general_purpose::STANDARD.encode(said),
    };
    let headers = event.params["responseHeaders"].as_array();
    // The body was handed over unpacked, so what said how it was packed goes.
    let packed = ["content-encoding", "content-length", "transfer-encoding"];
    let mut headers: Vec<Value> = headers
        .into_iter()
        .flatten()
        .filter(|h| !packed.contains(&text(&h["name"]).to_ascii_lowercase().as_str()))
        .cloned()
        .collect();
    // Beside the site's own policy, never in place of it: each one holds.
    headers.push(json!({"name": "Content-Security-Policy", "value": NO_SOCKETS}));
    cdp.call(
        on,
        "Fetch.fulfillRequest",
        json!({"requestId": id, "responseCode": status, "responseHeaders": headers, "body": body}),
    )
    .await
    .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enrolled::tests::acme;
    use crate::site::view::{tests::Script, Place};

    fn event(n: usize, address: &str) -> Event {
        Event {
            session: Some("S".into()),
            method: "Fetch.requestPaused".into(),
            params: json!({
                "requestId":n.to_string(),"request":{"method":"POST","url":address}
            }),
        }
    }

    /// A page writes what it asks for, and every reading lists it again.
    #[test]
    fn a_long_request_is_named_in_short() {
        let reads = Reads::default();
        let mut long = event(
            1,
            &format!("https://app.acme.example/{}", "a".repeat(60_000)),
        );
        long.params["request"]["method"] = "P".repeat(5000).into();
        assert!(matches!(reads.decide(&long, true), Decision::Stop));
        let row = reads.rows().1.remove(0);
        assert_eq!((row.method.len(), row.path.len()), (METHOD, PATH));
        // The owner is shown all of it.
        assert!(reads.candidate(&row.id).unwrap().write.address.len() > 60_000);
    }

    #[tokio::test]
    async fn only_a_press_can_hold_and_the_next_act_fails_every_pause() {
        let script = Script::default();
        let view = script.view(Place::of(&acme()).opened(true)).await.unwrap();
        let reads = view.reads.as_ref().unwrap();
        let own = "https://app.acme.example/save?q=hidden";
        for step in [
            Step::Read,
            Step::Back,
            Step::Open {
                address: own.into(),
            },
            Step::Type {
                reference: "e1".into(),
                text: "t".into(),
                submit: false,
            },
        ] {
            let _act = reads.acting(&step);
            assert!(matches!(reads.decide(&event(0, own), true), Decision::Stop));
        }
        assert_eq!(reads.rows().1.len(), 1);
        for step in [
            Step::Click {
                reference: "e1".into(),
            },
            Step::Choose {
                reference: "e2".into(),
                option: "x".into(),
            },
            Step::Type {
                reference: "e1".into(),
                text: "x".into(),
                submit: true,
            },
        ] {
            let _act = reads.acting(&step);
            for address in [
                "https://img.cdn.example/save",
                "http://app.acme.example/save",
                "https://other.example/save",
            ] {
                assert!(matches!(
                    reads.decide(&event(1, address), view.may_open(address)),
                    Decision::Stop
                ));
            }
            assert!(matches!(reads.decide(&event(2, own), true), Decision::Hold));
        }
        assert!(matches!(reads.decide(&event(3, own), true), Decision::Stop));
        {
            let _act = reads.acting(&Step::Click {
                reference: "e1".into(),
            });
            for n in 4..6 {
                assert!(matches!(reads.decide(&event(n, own), true), Decision::Hold));
            }
            assert!(matches!(reads.decide(&event(6, own), true), Decision::Stop));
            let mut missing = event(7, own);
            missing.params["request"]["hasPostData"] = true.into();
            assert!(matches!(reads.decide(&missing, true), Decision::Stop));
        }
        let (held, failed, incomplete) = reads.rows();
        assert_eq!(held.len(), 5);
        assert_eq!(failed.len(), 1);
        assert!(incomplete);
        assert!(!format!("{held:?}").contains("hidden"));
        view.step(&Step::Read).await.unwrap();
        assert_eq!(script.was_asked("Fetch.failRequest").len(), 5);
        assert!(reads.rows().0.is_empty());
        for n in 1..=25 {
            let address = format!("https://app.acme.example/{n}");
            assert!(matches!(
                reads.decide(&event(n, &address), true),
                Decision::Stop
            ));
        }
        assert_eq!(reads.rows().1.len(), 20);
        assert_eq!(reads.rows().1[0].path, "/6");
        assert_eq!(reads.rows().1.last().unwrap().path, "/25");
    }

    #[test]
    fn redirects_start_again_and_approval_names_the_exact_pause() {
        let own = "https://app.acme.example/save?item=1";
        let reads = Reads::default();
        let act = reads.acting(&Step::Click {
            reference: "e1".into(),
        });
        let mut first = event(1, own);
        first.params["resourceType"] = "Document".into();
        assert!(matches!(reads.decide(&first, true), Decision::Hold));
        let candidate = reads.take("w1").unwrap();
        let site = acme().digest();
        let digest = |c: &Candidate| c.digest(site, "turn", "q");
        let signed = digest(&candidate);
        let mut redirected = event(2, own);
        redirected.params["redirectedRequestId"] = "1".into();
        assert!(matches!(reads.decide(&redirected, true), Decision::Hold));
        assert_ne!(digest(&reads.take("w2").unwrap()), signed);
        drop(act);
        assert!(matches!(reads.decide(&redirected, true), Decision::Stop));
        // The answer to the write that was let go passes, once. The same
        // status on a write that was not is no answer, wherever it leads.
        let mut answer = first.clone();
        answer.params["responseStatusCode"] = 307.into();
        assert!(matches!(reads.decide(&answer, true), Decision::Ordinary));
        assert!(matches!(reads.decide(&answer, true), Decision::Stop));
        // The answer to a fetch is not stopped, so none is waited for.
        let mut fetched = event(2, own);
        fetched.params["resourceType"] = "Fetch".into();
        fetched.params["responseStatusCode"] = 307.into();
        assert!(matches!(reads.decide(&fetched, true), Decision::Stop));
        redirected.params["request"]["url"] = "https://app.acme.example/again".into();
        redirected.params["responseStatusCode"] = 307.into();
        assert!(matches!(reads.decide(&redirected, true), Decision::Stop));
        assert_ne!(candidate.digest(site, "another", "q"), signed);
        assert_ne!(candidate.digest(Digest::of(b"new"), "turn", "q"), signed);
        for field in 0..4 {
            let mut changed = candidate.clone();
            match field {
                0 => changed.write.address.push('2'),
                1 => changed.write.method = "PUT".into(),
                2 => changed.write.content_type = "text/plain".into(),
                _ => changed.write.body.push('x'),
            }
            assert_ne!(digest(&changed), signed);
        }
    }
}
