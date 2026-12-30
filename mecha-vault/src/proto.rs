//! What is said over the vault's socket.
//!
//! A frame is four bytes of length and that much JSON. A request to add or supply mail
//! is followed by the value as raw bytes, its length stated in the frame:
//! a secret is never inside the JSON, so it is never a string a parser
//! copied, and the service reads exactly its bytes into a buffer it wipes.
//!
//! The two ends can be different builds: the service is installed apart
//! from whatever calls it. So a refusal travels as a kind and the words
//! for it, and a kind this build has not heard of still reads.

use crate::definition::Definitions;
use crate::entry::{Digest, Entry, Handle, NewEntry};
use crate::fetch::{NotFetched, Period};
use crate::month::{SavedFile, VendorRow};
use crate::service::NotSent;
use crate::store::{Enrolled, Listed, Listing, Refusal};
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
    /// The browser signed-in sites are opened in, and how it is doing.
    Browser,
    /// Where the vault's own page is.
    Page,
    /// Signs in to an enrolled site with its approved entry.
    SignIn {
        site: String,
    },
    /// Which of the fields that were read is which.
    SignInWith {
        turn: String,
        form: crate::site::signin::Form,
    },
    /// The value follows the frame as for Add.
    SignInEmailed {
        turn: String,
        secret_len: usize,
    },
    /// The sites that are set up, by name.
    Sites,
    /// Opens a site it is signed in to, to be read.
    ReadSite {
        site: String,
    },
    /// One act on the page of the reading `turn` names.
    ReadStep {
        turn: String,
        step: crate::site::Step,
    },
    Held {
        site: String,
    },
    HeldAnswer {
        site: String,
        answer: crate::page::Finish,
    },
    HeldRefuse {
        site: String,
        question: String,
    },
    ReadEnd {
        turn: String,
    },
    /// A code that lets one device enrol its passkey on the vault's page.
    Invite,
    /// The enrolled passkeys.
    Passkeys,
    ForgetPasskey {
        id: String,
    },
    /// A vendor's invoices for one month, fetched by its definition. The
    /// vendor is named as its handle names it. Nothing else is the
    /// caller's to say: the host and the requests are the definition's.
    Fetch {
        vendor: String,
        period: Period,
    },
    /// One read of a vendor's, with its approved token on it. `target` is
    /// a path and query, and has to be one its definition lists as a
    /// lookup. The host, the token and every header are the vault's.
    Lookup {
        vendor: String,
        target: String,
    },
    /// Sets the vendors a month needs an invoice from: the ones with a
    /// charge on the owner's statement for it. The owner's side sets
    /// it; a call for the month cannot.
    Need {
        period: Period,
        vendors: Vec<String>,
    },
    /// The invoices a month needs: a fetch for each vendor on its list
    /// with nothing kept, and every kept file not yet said to be saved.
    /// The month is the one the charges are in.
    Month {
        period: Period,
    },
    /// The files of a month the caller wrote. They are not handed over
    /// again.
    Saved {
        period: Period,
        files: Vec<SavedFile>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    Added {
        entry: Entry,
    },
    Approved {
        entry: Entry,
    },
    Removed,
    Listing {
        listing: Listing,
    },
    Entry {
        listed: Listed,
    },
    Opens,
    Definitions {
        definitions: Definitions,
    },
    Invited {
        code: String,
        page: String,
    },
    Passkeys {
        keys: Vec<Enrolled>,
    },
    Forgotten,
    SignIn {
        step: crate::signing::Step,
    },
    Sites {
        names: Vec<String>,
    },
    Held {
        card: serde_json::Value,
    },
    Read {
        read: crate::reading::Read,
    },
    /// Where the page can be opened. With no address, `configured` tells a
    /// vault with no page from one whose page could not have its port,
    /// which its installer cannot put right.
    Page {
        address: Option<String>,
        configured: bool,
    },
    /// `None` where the vault has no browser of its own to look after.
    Browser {
        browser: Option<BrowserStatus>,
    },
    /// Followed on the wire by each invoice's file, in this order, each
    /// `len` bytes. A file is never inside the JSON.
    Fetched {
        invoices: Vec<Fetched>,
    },
    /// Followed on the wire by the answer's body, `len` bytes. The status
    /// is the vendor's: a 404 is an answer.
    Looked {
        status: u16,
        len: usize,
    },
    /// The list as it was stored: each vendor once, in order.
    Needed {
        vendors: Vec<String>,
    },
    /// Followed on the wire by each row's files, row by row and in each
    /// row's order, each `len` bytes.
    Month {
        vendors: Vec<VendorRow>,
    },
    Noted,
    Refused {
        kind: RefusalKind,
        message: String,
    },
}

/// How the vault's own browser is doing. What is not known yet is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserStatus {
    /// The build in use.
    pub in_use: Option<String>,
    /// Whether it started when the service last tried it.
    pub starts: Option<bool>,
    /// When Google was last asked and an answer was acted on, in seconds
    /// since 1970.
    pub checked_at: Option<u64>,
    /// What went wrong last, until it goes right.
    pub trouble: Option<String>,
}

/// One fetched invoice, without its file. Everything in it is the
/// vendor's, checked: the id is a plain path segment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fetched {
    pub id: String,
    pub period: Period,
    /// Hundredths, or `None` for a total that was not read. Never zero
    /// for "not read".
    pub amount_cents: Option<i64>,
    /// The bytes of its file that follow the frame.
    pub len: usize,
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
    /// The vendor has no definition.
    NoDefinition,
    /// A request was not sent, or its answer was not used: a name that
    /// did not resolve, an address that is internal, a redirect off the
    /// entry's list, an answer over the size allowed.
    NotSent,
    /// The vendor answered, and not with what its definition describes.
    Vendor,
    /// The whole fetch ran out of time. Requests were sent and uses of
    /// the token were counted before it did; nothing is handed over.
    TookTooLong,
    /// The month has no list of the vendors it needs.
    NoNeedList,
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

impl From<NotFetched> for Response {
    fn from(why: NotFetched) -> Response {
        let kind = match &why {
            NotFetched::NoDefinition(_) | NotFetched::NoInvoices(_) => RefusalKind::NoDefinition,
            NotFetched::NoMonthBefore(_) => RefusalKind::Invalid,
            // The entry's own refusal keeps its own word.
            NotFetched::NotSent(NotSent::Entry(refusal)) => return refusal.clone().into(),
            NotFetched::NotSent(NotSent::Request(_)) => RefusalKind::NotSent,
            // Not `NotSent`: it ran out of time after requests went out.
            NotFetched::TookTooLong => RefusalKind::TookTooLong,
            NotFetched::ListStatus(_)
            | NotFetched::AwsRefused(_)
            | NotFetched::ListUnreadable(_)
            | NotFetched::ListNotReadWhole { .. }
            | NotFetched::TooMany { .. }
            | NotFetched::FileStatus { .. }
            | NotFetched::NotAPdf { .. } => RefusalKind::Vendor,
        };
        Response::refused(kind, why.crossing())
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
            RefusalKind::Full,
            RefusalKind::NotAllowed,
            RefusalKind::NotWhatWasShown,
            RefusalKind::Definition,
            RefusalKind::NoDefinition,
            RefusalKind::NotSent,
            RefusalKind::Vendor,
            RefusalKind::TookTooLong,
            RefusalKind::NoNeedList,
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
