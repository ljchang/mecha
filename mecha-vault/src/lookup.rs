//! A lookup: one read an owner's program asks for by name, made with a
//! token that program never has.
//!
//! The caller says a vendor and a path with its query. **Which reads there
//! are is the definition's**, which root placed and the owner approved
//! with the entry: a `GET`, on the entry's one host, that the definition
//! lists under `lookups`. A request the definition lists for fetching
//! invoices is not one of them. The vendor's status and body come back,
//! and neither the token nor anything else that was sent does.
//!
//! **A client secret is traded, and never sent on a read.** Some APIs give
//! an application an id and a secret and take neither on a request: the
//! secret is posted to one path for a pass that lasts minutes, and the
//! pass is what a read carries. The path is in the entry's seal
//! ([`Carried::Traded`]), so the secret cannot be posted elsewhere. The
//! pass stays in this process's memory, for the entry and the definition
//! it was given under and no other.

use crate::attach::{holds, send_with, trade, Pass, Refused, Value};
use crate::entry::{Carried, Digest, EntryId, Handle, Kind, Method};
use crate::proto::{RefusalKind, Request, Response};
use crate::service::{NotSent, Service};
use crate::store::Refusal;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most of an answer that is handed over.
pub const MAX_BODY: usize = 2 << 20;
/// The longest one lookup takes, its sign-in included.
pub const BUDGET: Duration = Duration::from_secs(90);
/// How long before a pass runs out it is no longer used.
const EARLY: u64 = 60;
/// The longest a pass is kept, whatever the vendor says of it.
const LONGEST: u64 = 3600;

/// A pass, and what it was given under.
struct Held {
    pass: Arc<Pass>,
    entry: EntryId,
    approved_for: Digest,
    until: Instant,
}

/// One slot for each vendor with a definition. A slot is held across the
/// sign-in, so that callers who come together sign in once.
#[derive(Default)]
pub(crate) struct Passes(Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<Held>>>>>);

impl Passes {
    fn slot(&self, vendor: &str) -> Arc<tokio::sync::Mutex<Option<Held>>> {
        let mut slots = self.0.lock().unwrap_or_else(|e| e.into_inner());
        slots.entry(vendor.to_string()).or_default().clone()
    }
}

/// Why nothing came of a lookup. What crosses the socket holds nothing a
/// server chose.
enum NotLooked {
    NoDefinition(String),
    NoLookups(String),
    NotOne(String),
    NotSent(NotSent),
    TookTooLong,
}

impl From<NotSent> for NotLooked {
    fn from(why: NotSent) -> NotLooked {
        NotLooked::NotSent(why)
    }
}

impl From<Refused> for NotLooked {
    fn from(why: Refused) -> NotLooked {
        NotLooked::NotSent(NotSent::Request(why))
    }
}

impl From<NotLooked> for Response {
    fn from(why: NotLooked) -> Response {
        let (kind, words) = match why {
            NotLooked::NoDefinition(vendor) => (
                RefusalKind::NoDefinition,
                format!("{vendor} has no definition, so there is nothing to look up by"),
            ),
            NotLooked::NoLookups(vendor) => (
                RefusalKind::NoDefinition,
                format!("{vendor}'s definition lists no lookups"),
            ),
            NotLooked::NotOne(vendor) => (
                RefusalKind::Invalid,
                format!(
                    "that is not a lookup {vendor}'s definition lists: `mecha-vault vendors` \
                     shows them, and a path or a value takes letters, digits and . _ ~ - only"
                ),
            ),
            NotLooked::NotSent(NotSent::Entry(refusal)) => return refusal.into(),
            NotLooked::NotSent(NotSent::Request(refused)) => (
                match refused {
                    Refused::NoPass { .. } | Refused::HoldsKey => RefusalKind::Vendor,
                    _ => RefusalKind::NotSent,
                },
                refused.in_fixed_words(),
            ),
            NotLooked::TookTooLong => (
                RefusalKind::TookTooLong,
                format!(
                    "the lookup did not finish in {} seconds and was stopped",
                    BUDGET.as_secs()
                ),
            ),
        };
        Response::refused(kind, words)
    }
}

impl Service {
    /// Answers a lookup from the user `peer`: the vendor's status and
    /// body, or why not.
    pub async fn looked(
        &self,
        peer: u32,
        vendor: &str,
        target: &str,
    ) -> Result<(u16, Vec<u8>), Box<Response>> {
        let request = Request::Lookup {
            vendor: vendor.to_string(),
            target: target.to_string(),
        };
        if !self.may(peer, &request) {
            return Err(Box::new(Response::refused(
                RefusalKind::NotAllowed,
                "the vault answers its owner, and this is another user",
            )));
        }
        tokio::time::timeout(BUDGET, self.look(vendor, target))
            .await
            .unwrap_or(Err(NotLooked::TookTooLong))
            .map_err(|why| Box::new(why.into()))
    }

    async fn look(&self, vendor: &str, target: &str) -> Result<(u16, Vec<u8>), NotLooked> {
        let no_definition = || NotLooked::NoDefinition(vendor.to_string());
        let handle = Handle::new(vendor, Kind::ApiToken).map_err(|_| no_definition())?;
        // Read once: this one definition is what the approval must be for.
        let definitions = self.definitions();
        let definition = definitions
            .of(&handle)
            .map_err(|unreadable| NotSent::Entry(Refusal::Unreadable(unreadable)))?
            .ok_or_else(no_definition)?;
        let lookups = definition
            .looks_up()
            .ok()
            .filter(|lookups| !lookups.is_empty())
            .ok_or_else(|| NotLooked::NoLookups(vendor.to_string()))?;
        if !lookups.iter().any(|u| u.admits(Method::Get, target)) {
            return Err(NotLooked::NotOne(vendor.to_string()));
        }

        let approved_for = definition.digest();
        let mut limits = self.fetch_limits.list;
        limits.max_bytes = limits.max_bytes.min(MAX_BODY);
        // Asked of the store for every lookup, a pass in hand or not: an
        // entry removed or changed is not used a moment longer.
        let (entry, secret) = self.taken(&handle, &approved_for, Method::Get, target)?;
        let pass = match (&entry.carried, &definition.client_id) {
            (Some(Carried::Traded(_)), Some(client_id)) => {
                let slot = self.passes.slot(vendor);
                let mut held = slot.lock().await;
                let good = held.as_ref().filter(|held| {
                    held.entry == entry.id
                        && held.approved_for == approved_for
                        && Instant::now() < held.until
                });
                Some(match good {
                    Some(held) => held.pass.clone(),
                    None => {
                        let (pass, lasts) =
                            trade(&self.net, &entry, client_id, &secret, &limits).await?;
                        let pass = Arc::new(pass);
                        let lasts = lasts.min(LONGEST).saturating_sub(EARLY);
                        *held = Some(Held {
                            pass: pass.clone(),
                            entry: entry.id,
                            approved_for,
                            until: Instant::now() + Duration::from_secs(lasts),
                        });
                        pass
                    }
                })
            }
            _ => None,
        };
        let value = match &pass {
            Some(pass) => Value::Pass(pass),
            None => Value::Stored(&secret),
        };
        let answer = send_with(
            &self.net,
            &entry,
            value,
            &definition.headers,
            Method::Get,
            target,
            &limits,
        )
        .await?;
        if let (401, Some(pass)) = (answer.status, &pass) {
            // Ended before its time. The next lookup signs in again; this
            // one is answered as it was.
            let slot = self.passes.slot(vendor);
            let mut held = slot.lock().await;
            if held.as_ref().is_some_and(|h| Arc::ptr_eq(&h.pass, pass)) {
                *held = None;
            }
        }
        if holds(&answer.body, &secret) || pass.is_some_and(|pass| pass.is_in(&answer.body)) {
            return Err(Refused::HoldsKey.into());
        }
        Ok((answer.status, answer.body))
    }
}

#[cfg(test)]
pub(crate) mod tests;
