//! The wire a browser is driven over: Chrome's debugging protocol on a
//! pipe, one JSON message per NUL.
//!
//! **A pipe, never a port** (`BROWSER-DESIGN.md` §3). A debugging port on
//! loopback is unauthenticated: any local process can attach to it and own
//! the session. The inside relay alone hands descriptors 3 and 4 to
//! Chrome. The outside speaks the same bytes on relay stream 1.
//!
//! This file knows nothing about pages. It sends a call, matches the reply
//! by id, and hands on what the browser says unasked. Everything it reads
//! came from a process running third-party content, so a message is capped,
//! a reply that is not JSON ends the session rather than being guessed at,
//! and a call that gets no reply times out.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{broadcast, mpsc, oneshot};

/// The largest message read from the browser. A page's reading is far
/// smaller; a screenshot is the big case.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;
/// How long a call waits for its reply.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Unasked messages kept for a slow listener before it is told it lagged.
const EVENTS: usize = 1024;

/// Something the browser said that was not a reply.
#[derive(Debug, Clone)]
pub struct Event {
    pub method: String,
    pub params: Value,
    /// The page session it came from, when it came from one.
    pub session: Option<String>,
}

#[derive(Default)]
struct Calls {
    pending: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
    closed: Option<String>,
}

type Waiting = Arc<Mutex<Calls>>;

/// One connection to one browser.
pub struct Cdp {
    send: mpsc::Sender<Vec<u8>>,
    waiting: Waiting,
    next: AtomicU64,
    events: broadcast::WeakSender<Event>,
}

impl Cdp {
    /// Speak over `from` (what the browser writes) and `to` (what it reads).
    pub fn over<R, W>(mut from: R, mut to: W) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let waiting: Waiting = Arc::default();
        let (events, _) = broadcast::channel(EVENTS);
        let (send, mut outbox) = mpsc::channel::<Vec<u8>>(64);

        let subscriptions = events.downgrade();
        tokio::spawn({
            let waiting = Arc::clone(&waiting);
            async move {
                let write = async {
                    while let Some(message) = outbox.recv().await {
                        if let Err(e) = to.write_all(&message).await {
                            return format!("browser write failed: {e}");
                        }
                        if let Err(e) = to.flush().await {
                            return format!("browser flush failed: {e}");
                        }
                    }
                    "the browser closed".into()
                };
                let why = tokio::select! {
                    why = read_all(&mut from, &waiting, &events) => why,
                    why = write => why,
                };
                // Registering a call and recording the terminal error share
                // one lock, so a call racing pipe death cannot miss it.
                let mut calls = waiting.lock().unwrap_or_else(|e| e.into_inner());
                calls.closed = Some(why.clone());
                for (_, reply) in calls.pending.drain() {
                    let _ = reply.send(Err(why.clone()));
                }
            }
        });

        Cdp {
            send,
            waiting,
            next: AtomicU64::new(1),
            events: subscriptions,
        }
    }

    /// Call `method` and wait for its result. `session` names a page; the
    /// browser itself is `None`.
    pub async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(0);
        let (reply, answered) = oneshot::channel();
        {
            let mut calls = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(why) = &calls.closed {
                bail!("{method}: {why}");
            }
            calls.pending.insert(id, reply);
        }
        let forget = || {
            self.waiting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pending
                .remove(&id);
        };
        if self.send.send(bytes).await.is_err() {
            forget();
            let calls = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            bail!(
                "{method}: {}",
                calls.closed.as_deref().unwrap_or("the browser is gone")
            );
        }
        match tokio::time::timeout(CALL_TIMEOUT, answered).await {
            Ok(Ok(Ok(result))) => Ok(result),
            Ok(Ok(Err(why))) => Err(anyhow!("{method}: {why}")),
            Ok(Err(_)) => bail!("{method}: the browser is gone"),
            Err(_) => {
                forget();
                bail!("{method}: no reply in {} seconds", CALL_TIMEOUT.as_secs())
            }
        }
    }

    /// What the browser says unasked, from now on.
    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.events
            .upgrade()
            .map_or_else(|| broadcast::channel(1).1, |events| events.subscribe())
    }
}

/// Read messages until the pipe ends or says something unreadable. Returns
/// why it stopped, in words for whoever was waiting on a reply.
async fn read_all<R: AsyncRead + Unpin>(
    from: &mut R,
    waiting: &Waiting,
    events: &broadcast::Sender<Event>,
) -> String {
    let mut buf: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut chunk = vec![0u8; 64 * 1024];
    // How far `buf` is known to hold no NUL, so a long message is scanned
    // once and not from its start on every read.
    let mut scanned = 0;
    loop {
        while let Some(at) = buf[scanned..].iter().position(|b| *b == 0) {
            let end = scanned + at;
            scanned = 0;
            let message: Vec<u8> = buf.drain(..=end).collect();
            let Ok(value) = serde_json::from_slice::<Value>(&message[..end]) else {
                return "the browser sent something that is not a message".into();
            };
            route(value, waiting, events);
        }
        scanned = buf.len();
        if buf.len() > MAX_MESSAGE {
            return "the browser sent a message over the size limit".into();
        }
        match from.read(&mut chunk).await {
            Ok(0) => return "the browser closed".into(),
            Err(e) => return format!("browser read failed: {e}"),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

fn route(mut value: Value, waiting: &Waiting, events: &broadcast::Sender<Event>) {
    if let Some(id) = value.get("id").and_then(Value::as_u64) {
        let reply = waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .remove(&id);
        let Some(reply) = reply else { return };
        let answer = match value.get("error") {
            Some(error) => Err(error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the browser refused the call")
                .to_string()),
            None => Ok(value
                .get_mut("result")
                .map(Value::take)
                .unwrap_or(Value::Null)),
        };
        let _ = reply.send(answer);
        return;
    }
    let Some(method) = value.get("method").and_then(Value::as_str) else {
        return;
    };
    let _ = events.send(Event {
        method: method.to_string(),
        session: value
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string),
        params: value
            .get_mut("params")
            .map(Value::take)
            .unwrap_or(Value::Null),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    /// A stand-in browser: reads one call, answers with `reply(call)`.
    async fn one_call<F>(reply: F) -> Result<Value>
    where
        F: FnOnce(Value) -> Vec<u8> + Send + 'static,
    {
        let (ours_r, mut theirs_w) = duplex(1 << 16);
        let (mut theirs_r, ours_w) = duplex(1 << 16);
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut byte = [0u8; 1];
            while theirs_r.read_exact(&mut byte).await.is_ok() && byte[0] != 0 {
                buf.push(byte[0]);
            }
            let call: Value = serde_json::from_slice(&buf).unwrap();
            let _ = theirs_w.write_all(&reply(call)).await;
            // Held open, so "closed" is never why a test's call returned.
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let cdp = Cdp::over(ours_r, ours_w);
        cdp.call(
            Some("page-1"),
            "Page.navigate",
            json!({"url": "about:blank"}),
        )
        .await
    }

    #[tokio::test]
    async fn a_call_gets_the_reply_with_its_id_and_names_its_session() {
        let got = one_call(|call| {
            assert_eq!(call["method"], "Page.navigate");
            assert_eq!(call["sessionId"], "page-1");
            assert_eq!(call["params"]["url"], "about:blank");
            // An event and another call's reply come first and are not it.
            let mut out = Vec::new();
            for message in [
                json!({"method": "Page.frameNavigated", "params": {}}),
                json!({"id": 999, "result": {"wrong": true}}),
                json!({"id": call["id"], "result": {"frameId": "f1"}}),
            ] {
                out.extend(serde_json::to_vec(&message).unwrap());
                out.push(0);
            }
            out
        })
        .await
        .unwrap();
        assert_eq!(got["frameId"], "f1");
    }

    #[tokio::test]
    async fn a_refused_call_is_an_error_naming_the_method() {
        let err = one_call(|call| {
            let mut out = serde_json::to_vec(
                &json!({"id": call["id"], "error": {"code": -32000, "message": "Cannot navigate"}}),
            )
            .unwrap();
            out.push(0);
            out
        })
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("Page.navigate"), "{err}");
        assert!(err.contains("Cannot navigate"), "{err}");
    }

    /// What is not a message ends the session and says so: it is never
    /// skipped in the hope the next one parses.
    #[tokio::test]
    async fn something_that_is_not_a_message_ends_the_session() {
        let err = one_call(|_| b"not json\0".to_vec())
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a message"), "{err}");
    }

    #[tokio::test]
    async fn a_browser_that_goes_away_fails_the_call_waiting_on_it() {
        let (ours_r, theirs_w) = duplex(64);
        let (_theirs_r, ours_w) = duplex(64);
        let cdp = Cdp::over(ours_r, ours_w);
        let call =
            tokio::spawn(async move { cdp.call(None, "Browser.getVersion", json!({})).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(theirs_w);
        let err = call.await.unwrap().unwrap_err().to_string();
        assert!(err.contains("the browser closed"), "{err}");
    }

    #[tokio::test]
    async fn what_the_browser_says_unasked_reaches_a_listener() {
        let (ours_r, mut theirs_w) = duplex(1 << 12);
        let (_theirs_r, ours_w) = duplex(1 << 12);
        let cdp = Cdp::over(ours_r, ours_w);
        let mut events = cdp.events();
        let mut message = serde_json::to_vec(
            &json!({"method": "Page.loadEventFired", "sessionId": "s", "params": {"timestamp": 1}}),
        )
        .unwrap();
        message.push(0);
        theirs_w.write_all(&message).await.unwrap();
        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.method, "Page.loadEventFired");
        assert_eq!(event.session.as_deref(), Some("s"));
        assert_eq!(event.params["timestamp"], 1);
    }
}
