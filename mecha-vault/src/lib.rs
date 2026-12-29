//! A store for secrets that are written once and never read back.
//!
//! This is the vault of docs/VAULT-DESIGN.md §3, at rest: what an entry is,
//! how its value is sealed, and the approval an entry needs before it is
//! used. There is no service in front of it yet and no code that uses a
//! secret; those are later steps, and they are the only things that will
//! ever open one.
//!
//! Three rules shape the types here.
//!
//! - **No verb returns a value.** [`Secret`] goes in through
//!   [`Store::add`] and nothing public gives one back. It does not print,
//!   does not serialize and cannot be cloned.
//! - **An entry is bound to what it is for.** Its origins, and for a token
//!   the requests it may be attached to, are fixed when it is made. The
//!   value is sealed with those fields as associated data
//!   ([`Entry::binding`]), so editing them on disk does not move a secret
//!   to another site: it makes the secret unopenable.
//! - **An entry made or changed after an approval is not the approved
//!   one.** Every entry has a random id made when it is added, the id is
//!   part of the binding, and an approval records the binding. Removing an
//!   entry and adding one with the same handle, account and origins gives
//!   a new id, so the old approval does not cover it ([`Store::usable`]).
//!
//! This crate must not depend on the agent, and the agent must not depend
//! on it (`tests/no_edge.rs`).

#[cfg(target_os = "macos")]
pub mod accounts;
pub mod attach;
pub mod aws;
pub mod client;
pub mod definition;
pub mod enrolled;
mod entry;
pub mod fetch;
pub mod lookup;
pub mod month;
pub mod page;
pub mod passkey;
pub mod proto;
pub mod reading;
pub mod relay;
mod seal;
pub mod service;
pub mod signing;
mod sigv4;
pub mod site;
mod store;
pub mod totp;
pub mod words;

pub use entry::{
    Carried, Digest, Entry, EntryId, Handle, HostPattern, Invalid, Kind, Method, NewEntry, Origin,
    PathPattern, Use,
};
pub use seal::{Key, Secret, MAX_SECRET};
pub use store::{
    Counters, Enrolled, Listed, Listing, Refusal, Standing, Store, Unreadable, MAX_ENTRIES,
};

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(char::from_digit((b >> 4) as u32, 16).expect("a nibble"));
        out.push(char::from_digit((b & 0xf) as u32, 16).expect("a nibble"));
    }
    out
}

/// Lowercase hex only, so one value has one spelling on disk.
pub(crate) fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    s.as_bytes()
        .chunks(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}
