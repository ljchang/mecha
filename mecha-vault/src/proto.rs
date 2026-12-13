//! What is said over the vault's socket.
//!
//! A frame is four bytes of length and that much JSON. A request to add
//! is followed by the value as raw bytes, its length stated in the frame:
//! a secret is never inside the JSON, so it is never a string a parser
//! copied, and the service reads exactly its bytes into a buffer it wipes.
//!
//! The two ends can be different builds: the service is installed apart
//! from whatever calls it. So a refusal travels as a kind and the words
//! for it, and a kind this build has not heard of still reads.

use crate::definition::Definitions;
use crate::entry::{Digest, Entry, Handle, NewEntry};
use crate::store::{Listed, Listing, Refusal};
use serde::{Deserialize, Serialize};

/// The largest request the service will read. The largest there is, an
/// add of the largest entry the rules allow, is about a tenth of it. Kept
/// small because it is what a caller's four bytes can make the service
/// set aside.
pub const MAX_FRAME: usize = 1 << 20;

/// The largest answer a client will read. A listing of every entry a
/// vault can hold is under it: the store holds at most
/// [`crate::store::MAX_ENTRIES`], and a test fills one with the largest
/// entries the rules allow and measures the frame, which came to 12 MB.
pub const MAX_ANSWER: usize = 16 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// Followed on the wire by `secret_len` bytes: the value.
    Add {
        entry: NewEntry,
        secret_len: usize,
    },
    /// `shown` is the binding of the entry the owner was shown, and
    /// `definition` the digest of the vendor's definition shown with it,
    /// if the vendor has one. The service approves that entry for that
    /// definition, or nothing.
    Approve {
        handle: Handle,
        shown: Digest,
        #[serde(default)]
        definition: Option<Digest>,
    },
    Remove {
        handle: Handle,
    },
    List,
    /// One entry, as a listing would show it. What `approve` and `remove`
    /// show the owner, so neither pays for, or fails with, the whole
    /// listing.
    Get {
        handle: Handle,
    },
    /// Whether an entry's value opens under this machine's key.
    Check {
        handle: Handle,
    },
    /// The vendors' definitions the service reads, and the files beside
    /// them that are not one.
    Definitions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    Added { entry: Entry },
    Approved { entry: Entry },
    Removed,
    Listing { listing: Listing },
    Entry { listed: Listed },
    Opens,
    Definitions { definitions: Definitions },
    Refused { kind: RefusalKind, message: String },
}

/// Why, as one closed word a caller can act on. The words for a person
/// travel beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalKind {
    Invalid,
    Exists,
    NoSuchEntry,
    NotApproved,
    ChangedSinceApproval,
    SealBroken,
    Unreadable,
    Store,
    /// The vault holds as many entries as it will.
    Full,
    /// The caller is not one who may ask this.
    NotAllowed,
    /// The entry is not the one the owner was shown.
    NotWhatWasShown,
    /// The vendor's definition cannot be read, or the entry is not the
    /// one it describes.
    Definition,
    /// The request could not be read.
    Protocol,
    /// A kind a later build added.
    #[serde(other)]
    Unknown,
}

impl Response {
    pub fn refused(kind: RefusalKind, message: impl Into<String>) -> Response {
        Response::Refused {
            kind,
            message: message.into(),
        }
    }
}

impl From<Refusal> for Response {
    fn from(refusal: Refusal) -> Response {
        let kind = match &refusal {
            Refusal::Invalid(_) => RefusalKind::Invalid,
            Refusal::Exists(_) => RefusalKind::Exists,
            Refusal::NoSuchEntry(_) => RefusalKind::NoSuchEntry,
            Refusal::NotApproved(_) => RefusalKind::NotApproved,
            Refusal::ChangedSinceApproval(_) => RefusalKind::ChangedSinceApproval,
            Refusal::SealBroken(_) => RefusalKind::SealBroken,
            Refusal::Unreadable(_) => RefusalKind::Unreadable,
            Refusal::Store(_) => RefusalKind::Store,
            Refusal::Full => RefusalKind::Full,
        };
        Response::refused(kind, refusal.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_from_a_later_build_still_reads() {
        let later = r#"{"result":"refused","kind":"passkey_needed","message":"use the page"}"#;
        assert_eq!(
            serde_json::from_str::<Response>(later).unwrap(),
            Response::refused(RefusalKind::Unknown, "use the page")
        );
        // Every kind this build knows goes out and comes back as itself.
        for kind in [
            RefusalKind::Invalid,
            RefusalKind::Exists,
            RefusalKind::NoSuchEntry,
            RefusalKind::NotApproved,
            RefusalKind::ChangedSinceApproval,
            RefusalKind::SealBroken,
            RefusalKind::Unreadable,
            RefusalKind::Store,
            RefusalKind::NotAllowed,
            RefusalKind::NotWhatWasShown,
            RefusalKind::Definition,
            RefusalKind::Protocol,
        ] {
            let text = serde_json::to_string(&Response::refused(kind, "x")).unwrap();
            assert_eq!(
                serde_json::from_str::<Response>(&text).unwrap(),
                Response::refused(kind, "x"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_request_names_no_value_and_takes_no_unknown_field() {
        let add = r#"{"op":"add","entry":{"handle":"acme-cloud/api_token","username":null,"origins":["https://api.example.com"],"uses":[{"method":"GET","path":"/v2/invoices"}],"hops":[]},"secret_len":20}"#;
        assert!(matches!(
            serde_json::from_str::<Request>(add).unwrap(),
            Request::Add { secret_len: 20, .. }
        ));
        let with_value = add.replace("\"secret_len\":20", "\"secret_len\":20,\"secret\":\"x\"");
        assert!(serde_json::from_str::<Request>(&with_value).is_err());
        assert!(serde_json::from_str::<Request>(
            r#"{"op":"read","handle":"acme-cloud/api_token"}"#
        )
        .is_err());
    }
}
