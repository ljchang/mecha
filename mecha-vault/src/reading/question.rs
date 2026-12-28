//! One question per reading at a time. A wait owns only a receiver, so
//! neither the answer nor the owner's live view waits behind it. Losing
//! the question withdraws both challenges, including ones on other devices.

use super::*;
use crate::page::{Door, Permission};
use crate::proto::Request;
use crate::site::reads::Candidate;
use crate::site::request::MAX_ALLOWED;
use serde_json::{json, Value};
use tokio::sync::watch;

const ASK: Duration = Duration::from_secs(15 * 60);
const WAIT: Duration = Duration::from_secs(50);
const EXPIRED: &str = "the time ran out";
const CHANGED: &str = "the site or the request has changed";
const CLOSED: &str = "the site was closed or the question ended";

pub(super) struct Question {
    id: String,
    request: Candidate,
    door: Arc<Door>,
    pub(super) until: Instant,
    answer: watch::Sender<Option<String>>,
}

impl Drop for Question {
    fn drop(&mut self) {
        self.door.withdraw(&self.id)
    }
}

fn decided(s: impl Into<String>) -> Response {
    read(Read::Decided { message: s.into() })
}

impl Open {
    pub(super) fn waiting(&self) -> bool {
        self.question
            .as_ref()
            .is_some_and(|q| q.answer.borrow().is_none())
    }

    pub(super) fn ask(&mut self, door: Arc<Door>, request: &str) -> Response {
        if self.waiting() {
            return decided("a question is already open");
        }
        if self.asks >= 5 {
            return decided("only five questions may be asked per reading");
        }
        let Some(candidate) = self.view.reads.as_ref().and_then(|r| r.candidate(request)) else {
            return decided("that request is no longer there");
        };
        if self.declined.contains(&candidate.write.refused_key()) {
            return decided("the owner already said no");
        }
        if !candidate.sendable() {
            if let Err(why) = candidate.write.kind() {
                return decided(why);
            }
            if self.site.allowed.len() >= MAX_ALLOWED {
                return decided("the site's list is full");
            }
        }
        let id = match crate::page::a_token() {
            Ok(id) => id,
            Err(why) => return decided(why),
        };
        self.asks += 1;
        self.last = Instant::now();
        let until = (self.last + ASK).min(self.began + WHOLE);
        self.question = Some(Question {
            id,
            request: candidate,
            door,
            until,
            answer: watch::channel(None).0,
        });
        read(Read::Waiting)
    }

    pub(super) async fn expire(&mut self) {
        if let Some(q) = &self.question {
            if self.waiting() && Instant::now() >= q.until {
                self.finish_request(false, EXPIRED).await;
            }
        }
    }

    async fn finish_request(&mut self, send: bool, message: &str) -> bool {
        let Some(q) = &self.question else {
            return false;
        };
        q.door.withdraw(&q.id);
        let ok = if q.request.sendable() {
            match self.view.reads.as_ref().and_then(|r| r.take(&q.request.id)) {
                Some(candidate) => matches!(
                    tokio::time::timeout(
                        Duration::from_secs(5),
                        candidate.settle(&self.view.cdp, send)
                    )
                    .await,
                    Ok(Ok(()))
                ),
                None => false,
            }
        } else {
            !send
        };
        let said = if ok || !send {
            message
        } else {
            "the send could not be confirmed. Check the page and do not repeat it"
        };
        q.answer.send_replace(Some(said.to_string()));
        self.last = Instant::now();
        ok
    }

    async fn owner(&mut self, service: &Service, request: &Request) -> Result<Value, String> {
        self.expire().await;
        let q = self
            .question
            .as_ref()
            .filter(|_| self.waiting())
            .ok_or(CLOSED)?;
        let reads = self.view.reads.as_ref().ok_or(CLOSED)?;
        reads.whole().map_err(|_| CLOSED)?;
        if let Request::HeldRefuse { question, .. } = request {
            if *question != q.id {
                return Err(CHANGED.into());
            }
            self.declined.push(q.request.write.refused_key());
            self.finish_request(false, "the owner said no").await;
            return Ok(json!({"done":"refused"}));
        }
        let current = if q.request.sendable() {
            reads.candidate(&q.request.id).ok_or(CLOSED)?
        } else {
            q.request.clone()
        };
        let shown = self.site.digest();
        let digest = current.digest(shown, &self.turn, &q.id);
        let w = &current.write;
        let can = current.sendable();
        let kind = if self.site.allowed.len() >= MAX_ALLOWED {
            Err("The site's list of allowed kinds is full.")
        } else {
            w.kind()
        };
        let permission = service.with_store(|store, _, _| -> Result<_, String> {
            let sites = store.sites().map_err(|_| CHANGED)?;
            if !sites.iter().any(|s| s.digest() == shown) {
                return Err(CHANGED.into());
            }
            match request {
                Request::Held { .. } => Ok(None),
                Request::HeldAnswer { answer, .. } => {
                    let permission = q.door.permission(store, answer, digest)?;
                    match permission {
                        Permission::Send if !can => {
                            return Err("that request already failed".into())
                        }
                        Permission::Allow => {
                            let mut site = self.site.clone();
                            site.allowed.push(kind.clone()?);
                            store
                                .enrol_site(site.clone(), Some(&shown))
                                .map_err(|e| e.to_string())?;
                            self.site = site;
                        }
                        _ => {}
                    }
                    Ok(Some(permission))
                }
                _ => Err(CLOSED.into()),
            }
        })?;
        if let Some(permission) = permission {
            let said = match (permission, can) {
                (Permission::Send, _) => "sent once",
                (Permission::Allow, true) => "allowed and sent",
                (Permission::Allow, false) => {
                    "allowed for future requests. The earlier request was not sent"
                }
            };
            if !self.finish_request(can, said).await {
                return Err(match permission {
                    Permission::Send => "the send could not be confirmed",
                    Permission::Allow => {
                        "the kind is allowed from now on, but this send could not be confirmed"
                    }
                }
                .into());
            }
            return Ok(json!({"done":said}));
        }
        let offer = |p| q.door.offer(p, digest, &q.id);
        let mut card = json!({"site":self.site.name,"account":self.site.account,"question":q.id,
            "method":w.method,"address":w.address,"content_type":w.content_type,"body":w.shown(),
            "sendable": can,"seconds":q.until.saturating_duration_since(Instant::now()).as_secs()});
        if can {
            card["send"] = offer(Permission::Send)?;
        }
        match kind {
            Ok(k) => {
                card["kind"] = k.words().into();
                card["allow"] = offer(Permission::Allow)?;
            }
            Err(why) => card["cannot"] = why.into(),
        }
        Ok(card)
    }
}

impl Service {
    pub(crate) async fn held(&self, name: &str, request: &Request) -> Response {
        let readings = &self.signings.readings;
        let Some(mut slot) = readings.slot().await else {
            return busy();
        };
        let result = match slot
            .as_mut()
            .filter(|o| o.site.name == name && o.began + WHOLE > Instant::now())
        {
            Some(open) => open.owner(self, request).await,
            None => Err(CLOSED.into()),
        };
        match result {
            Ok(card) => Response::Held { card },
            Err(why) => Response::refused(RefusalKind::Invalid, why),
        }
    }
}

impl Readings {
    pub(super) async fn wait(&self, turn: &str) -> Response {
        let (mut answer, until, stop) = {
            let Some(mut slot) = self.slot().await else {
                return busy();
            };
            let Some(open) = slot.as_mut().filter(|o| o.turn == turn) else {
                return over(ENDED);
            };
            open.expire().await;
            open.last = Instant::now();
            let Some(q) = &open.question else {
                return decided("no question is open");
            };
            let Some((_, stop)) = self.now().clone() else {
                return over(ENDED);
            };
            (q.answer.subscribe(), q.until, stop)
        };
        let until = (Instant::now() + WAIT).min(until);
        tokio::select! {
            _=stop.cancelled()=>over(TAKEN),
            result=tokio::time::timeout_at(until,answer.wait_for(Option::is_some))=>match result {
                Ok(Ok(message))=>decided(message.clone().unwrap_or_default()),
                Ok(Err(_))=>over(ENDED),
                Err(_)=>read(Read::Waiting),
            }
        }
    }
}
