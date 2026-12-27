//! What a browser opened to *read* a signed-in site may send: a `GET` or a
//! `HEAD`, and nothing else (docs/BROWSER-DESIGN.md §6). Which hosts it may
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

/// Lets a page fetch and open no socket.
const NO_SOCKETS: &str = "connect-src http: https:";
/// The most kinds of request told of. A page chooses what it asks for.
const MOST: usize = 40;
/// The most of a path told.
const PATH: usize = 200;

/// A request the site made and was refused: its method and where it was
/// going. Not what it carried, and not its search, which may be long.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Refused {
    pub method: String,
    pub host: String,
    pub path: String,
}

/// The rule for one browser, and what it has refused.
#[derive(Debug, Default)]
pub struct Reads {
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
    /// Whether it may; an error is one that must not, being out of reach.
    pub(super) async fn hold(&self, cdp: &Cdp, session: &str, kind: &str) -> Result<bool> {
        if kind == "service_worker" {
            return Ok(false);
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
        // The kinds of response a page or a worker is made from, `Other`
        // being a worker's own script. What a page fetches is not replaced:
        // it can be endless.
        let mut patterns = vec![json!({"urlPattern": "*"})];
        patterns.extend(
            ["Document", "Script", "Other"].map(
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
        if matches!(kind, "page" | "iframe") {
            // The second is without effect, and without a word, but for the first.
            cdp.call(on, "Network.enable", json!({})).await?;
            cdp.call(
                on,
                "Network.setBypassServiceWorker",
                json!({"bypass": true}),
            )
            .await?;
        }
        Ok(true)
    }

    /// Answers one paused request or response. `may_open` is whether a main
    /// page may load from its address; `framed`, that it is not one.
    pub(super) async fn answer(
        &self,
        cdp: &Cdp,
        event: &Event,
        framed: bool,
        may_open: bool,
    ) -> Result<()> {
        let on = event.session.as_deref();
        let params = &event.params;
        let id = &params["requestId"];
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
        let request = &params["request"];
        let method = text(&request["method"]);
        if !matches!(method, "GET" | "HEAD") {
            self.refuse(method, text(&request["url"]));
            return stop(cdp, on, id).await;
        }
        if params["resourceType"] == "Document" && !framed && !may_open {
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
                method: method.chars().take(20).collect(),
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
