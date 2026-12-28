//! The owner's proof on the vault's own page: a passkey
//! (docs/VAULT-DESIGN.md §3, V8).
//!
//! What a browser hands back is checked here, and nothing here listens or
//! stores. A signature counts when all of it holds: it is over the
//! challenge the vault made for one act, it was made on the vault's own
//! origin and not in a frame of another's, for the vault's host, with the
//! owner verified (a fingerprint, a face, a PIN) and not only present, and
//! by a key that was enrolled.
//!
//! Only ES256 is taken, which every passkey maker offers, so a key is a
//! point on one curve and its form in the browser's answer is one fixed
//! run of bytes. That is matched as bytes: the vault has no CBOR parser.
//! The attestation is not asked for. It would say which maker's device
//! holds the key, and the vault does not choose between them.
//!
//! The signature counter is not read. A passkey kept in step across the
//! owner's devices reports zero always, so a rule on it would hold for
//! nobody here.

use crate::entry::{Digest, Invalid};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::digest::{digest, SHA256};
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};
use serde::{Deserialize, Serialize};
use std::fmt;

/// The longest a credential's id may be, which is WebAuthn's own limit.
const MAX_ID: usize = 1023;

/// Where the vault's page is, as setup recorded it. A signature made
/// anywhere else is refused, so a page moved onto another origin loses
/// the vault instead of joining it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    origin: String,
    host: String,
}

impl Page {
    /// `https://host` or `https://host:port`, written as a browser writes
    /// it: lower case, no path, and no port where it is 443.
    pub fn parse(origin: &str) -> Result<Page, Invalid> {
        let wrong = |why: &str| Invalid(format!("{origin:?} is not a page's origin: {why}"));
        let rest = origin
            .strip_prefix("https://")
            .ok_or_else(|| wrong("a passkey works over https only"))?;
        let (host, port) = match rest.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        };
        if let Some(port) = port {
            let number: u16 = port.parse().map_err(|_| wrong("its port is not one"))?;
            if number == 0 || number == 443 || number.to_string() != port {
                return Err(wrong("its port is not as a browser writes it"));
            }
        }
        let label = |l: &str| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        if !host.contains('.') || !host.split('.').all(label) {
            return Err(wrong("its host is not a full name in lower case"));
        }
        if host
            .split('.')
            .all(|l| l.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(wrong("a passkey belongs to a name and not to an address"));
        }
        Ok(Page {
            origin: origin.into(),
            host: host.into(),
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// What the passkey is for: the host, with no port.
    pub fn host(&self) -> &str {
        &self.host
    }
}

/// The bytes a browser is asked to sign for one act: a number used once,
/// and exactly what is being approved. So a signature given for one act
/// is no signature for another, and none is good twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Challenge([u8; 32]);

impl Challenge {
    pub fn of(once: &[u8; 32], act: &Digest) -> Challenge {
        let mut bytes = b"mecha-vault: a challenge, v1\0".to_vec();
        bytes.extend_from_slice(once);
        bytes.extend_from_slice(&act.0);
        Challenge(Digest::of(&bytes).0)
    }

    /// As a browser is given it and gives it back.
    pub fn text(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }
}

/// An enrolled key: the public half, which proves nothing by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passkey {
    /// The credential's id, base64url.
    pub id: String,
    /// The point, base64url: `04`, x, y.
    point: String,
}

/// What a browser answers to an enrolment.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrolment {
    pub client_data: String,
    pub authenticator_data: String,
}

/// What a browser answers to a request for a signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    pub id: String,
    pub client_data: String,
    pub authenticator_data: String,
    pub signature: String,
}

/// Why a browser's answer is not the owner's proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotProof {
    /// Not in the form a browser answers in.
    Malformed,
    /// An enrolment where a signature was asked for, or the reverse.
    WrongCeremony,
    /// Over another challenge.
    WrongChallenge,
    /// Made on another origin.
    WrongOrigin,
    /// Made inside a frame on another site's page.
    Framed,
    /// For another host's passkey.
    WrongHost,
    /// The device did not say it verified who holds it.
    NotVerified,
    /// A kind of key the vault does not take.
    WrongKind,
    /// By a key that is not enrolled.
    NotEnrolled,
    /// The signature is not this key's over this answer.
    BadSignature,
}

impl fmt::Display for NotProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NotProof::Malformed => "the browser's answer cannot be read",
            NotProof::WrongCeremony => "the browser answered another question",
            NotProof::WrongChallenge => "that was signed for something else",
            NotProof::WrongOrigin => "that was signed on another page",
            NotProof::Framed => "that was signed inside another site's page",
            NotProof::WrongHost => "that passkey is another site's",
            NotProof::NotVerified => "the device did not check who is holding it",
            NotProof::WrongKind => "that kind of passkey is not one the vault takes",
            NotProof::NotEnrolled => "that passkey is not enrolled here",
            NotProof::BadSignature => "the signature is not that passkey's",
        })
    }
}

impl std::error::Error for NotProof {}

/// The part of a browser's account of a ceremony the vault reads. It may
/// hold more: a browser is allowed to add fields.
#[derive(Deserialize)]
struct ClientData {
    #[serde(rename = "type")]
    ceremony: String,
    challenge: String,
    origin: String,
    #[serde(rename = "crossOrigin", default)]
    cross_origin: bool,
    #[serde(rename = "topOrigin", default)]
    top_origin: Option<String>,
}

fn decoded(text: &str) -> Result<Vec<u8>, NotProof> {
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| NotProof::Malformed)
}

fn client_data(
    bytes: &[u8],
    ceremony: &str,
    page: &Page,
    challenge: &Challenge,
) -> Result<(), NotProof> {
    let said: ClientData = serde_json::from_slice(bytes).map_err(|_| NotProof::Malformed)?;
    if said.ceremony != ceremony {
        return Err(NotProof::WrongCeremony);
    }
    if said.challenge != challenge.text() {
        return Err(NotProof::WrongChallenge);
    }
    if said.origin != page.origin {
        return Err(NotProof::WrongOrigin);
    }
    if said.cross_origin || said.top_origin.is_some() {
        return Err(NotProof::Framed);
    }
    Ok(())
}

const PRESENT: u8 = 1 << 0;
const VERIFIED: u8 = 1 << 2;
const HAS_KEY: u8 = 1 << 6;
/// The host's hash, the flags and the counter.
const HEAD: usize = 32 + 1 + 4;

/// The device's own account, as far as the counter. What follows is given
/// back.
fn device_data<'a>(bytes: &'a [u8], page: &Page) -> Result<(u8, &'a [u8]), NotProof> {
    if bytes.len() < HEAD {
        return Err(NotProof::Malformed);
    }
    if bytes[..32] != *digest(&SHA256, page.host.as_bytes()).as_ref() {
        return Err(NotProof::WrongHost);
    }
    let flags = bytes[32];
    if flags & PRESENT == 0 || flags & VERIFIED == 0 {
        return Err(NotProof::NotVerified);
    }
    Ok((flags, &bytes[HEAD..]))
}

/// An ES256 key in the one encoding CTAP2 allows: a map of five, key type
/// 2, algorithm -7, curve 1, then x and y as 32 bytes each.
const KEY_BEFORE_X: [u8; 10] = [0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
const KEY_BEFORE_Y: [u8; 3] = [0x22, 0x58, 0x20];

fn point(key: &[u8]) -> Result<[u8; 65], NotProof> {
    let x = key.strip_prefix(&KEY_BEFORE_X).ok_or(NotProof::WrongKind)?;
    let (x, rest) = x.split_at_checked(32).ok_or(NotProof::Malformed)?;
    let y = rest
        .strip_prefix(&KEY_BEFORE_Y)
        .ok_or(NotProof::Malformed)?;
    let y = y.get(..32).ok_or(NotProof::Malformed)?;
    let mut point = [4u8; 65];
    point[1..33].copy_from_slice(x);
    point[33..].copy_from_slice(y);
    Ok(point)
}

/// The key a browser made for this challenge. Whether the owner may enrol
/// one at all is the caller's to have settled: this proves only that the
/// answer is to the vault's own question.
pub fn enrolled(
    answer: &Enrolment,
    page: &Page,
    challenge: &Challenge,
) -> Result<Passkey, NotProof> {
    client_data(
        &decoded(&answer.client_data)?,
        "webauthn.create",
        page,
        challenge,
    )?;
    let device = decoded(&answer.authenticator_data)?;
    let (flags, rest) = device_data(&device, page)?;
    if flags & HAS_KEY == 0 {
        return Err(NotProof::Malformed);
    }
    // The maker's id for the model, then the credential's id by its length.
    let rest = rest.get(16..).ok_or(NotProof::Malformed)?;
    let (len, rest) = rest.split_at_checked(2).ok_or(NotProof::Malformed)?;
    let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
    if len == 0 || len > MAX_ID {
        return Err(NotProof::Malformed);
    }
    let (id, key) = rest.split_at_checked(len).ok_or(NotProof::Malformed)?;
    Ok(Passkey {
        id: URL_SAFE_NO_PAD.encode(id),
        point: URL_SAFE_NO_PAD.encode(point(key)?),
    })
}

/// Which of the enrolled keys signed this challenge, or why none did.
pub fn proven<'a>(
    signed: &Signed,
    page: &Page,
    challenge: &Challenge,
    keys: &'a [Passkey],
) -> Result<&'a Passkey, NotProof> {
    let client = decoded(&signed.client_data)?;
    client_data(&client, "webauthn.get", page, challenge)?;
    let device = decoded(&signed.authenticator_data)?;
    device_data(&device, page)?;
    let key = keys
        .iter()
        .find(|k| k.id == signed.id)
        .ok_or(NotProof::NotEnrolled)?;
    let mut message = device;
    message.extend_from_slice(digest(&SHA256, &client).as_ref());
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, decoded(&key.point)?)
        .verify(&message, &decoded(&signed.signature)?)
        .map_err(|_| NotProof::BadSignature)?;
    Ok(key)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};

    /// A device that answers as a browser would, and can be told to
    /// answer wrongly.
    pub(crate) struct Device {
        key: EcdsaKeyPair,
        id: Vec<u8>,
        pub origin: String,
        pub host: String,
        pub flags: u8,
        pub extra: &'static str,
    }

    impl Device {
        pub(crate) fn new(page: &Page, id: &[u8]) -> Device {
            let random = SystemRandom::new();
            let alg = &ECDSA_P256_SHA256_ASN1_SIGNING;
            let made = EcdsaKeyPair::generate_pkcs8(alg, &random).unwrap();
            Device {
                key: EcdsaKeyPair::from_pkcs8(alg, made.as_ref(), &random).unwrap(),
                id: id.to_vec(),
                origin: page.origin().into(),
                host: page.host().into(),
                flags: PRESENT | VERIFIED,
                extra: r#","crossOrigin":false"#,
            }
        }

        fn client(&self, ceremony: &str, challenge: &Challenge) -> Vec<u8> {
            format!(
                r#"{{"type":"{ceremony}","challenge":"{}","origin":"{}"{}}}"#,
                challenge.text(),
                self.origin,
                self.extra
            )
            .into_bytes()
        }

        fn head(&self, flags: u8) -> Vec<u8> {
            let mut out = digest(&SHA256, self.host.as_bytes()).as_ref().to_vec();
            out.push(flags);
            out.extend_from_slice(&[0; 4]);
            out
        }

        pub(crate) fn enrol(&self, challenge: &Challenge) -> Enrolment {
            let mut device = self.head(self.flags | HAS_KEY);
            device.extend_from_slice(&[7; 16]);
            device.extend_from_slice(&(self.id.len() as u16).to_be_bytes());
            device.extend_from_slice(&self.id);
            let point = self.key.public_key().as_ref();
            device.extend_from_slice(&KEY_BEFORE_X);
            device.extend_from_slice(&point[1..33]);
            device.extend_from_slice(&KEY_BEFORE_Y);
            device.extend_from_slice(&point[33..]);
            Enrolment {
                client_data: URL_SAFE_NO_PAD.encode(self.client("webauthn.create", challenge)),
                authenticator_data: URL_SAFE_NO_PAD.encode(device),
            }
        }

        pub(crate) fn sign(&self, challenge: &Challenge) -> Signed {
            let client = self.client("webauthn.get", challenge);
            let device = self.head(self.flags);
            let mut message = device.clone();
            message.extend_from_slice(digest(&SHA256, &client).as_ref());
            let signature = self.key.sign(&SystemRandom::new(), &message).unwrap();
            Signed {
                id: URL_SAFE_NO_PAD.encode(&self.id),
                client_data: URL_SAFE_NO_PAD.encode(client),
                authenticator_data: URL_SAFE_NO_PAD.encode(device),
                signature: URL_SAFE_NO_PAD.encode(signature.as_ref()),
            }
        }
    }

    fn page() -> Page {
        Page::parse("https://host.example.ts.net:8445").unwrap()
    }

    fn challenge(act: &[u8]) -> Challenge {
        Challenge::of(&[3; 32], &Digest::of(act))
    }

    #[test]
    fn an_enrolled_key_signs_and_only_for_what_was_asked() {
        let (page, asked) = (page(), challenge(b"enrol"));
        let device = Device::new(&page, b"one");
        let key = enrolled(&device.enrol(&asked), &page, &asked).unwrap();
        let act = challenge(b"replace the password");
        let signed = device.sign(&act);
        let keys = [key.clone()];
        assert_eq!(proven(&signed, &page, &act, &keys), Ok(&key));
        let other = challenge(b"remove the password");
        assert_eq!(
            proven(&signed, &page, &other, &keys),
            Err(NotProof::WrongChallenge)
        );
        let again = Challenge::of(&[4; 32], &Digest::of(b"replace the password"));
        assert_eq!(
            proven(&signed, &page, &again, &keys),
            Err(NotProof::WrongChallenge),
            "the same act asked a second time"
        );
        assert_eq!(
            proven(&signed, &page, &act, &[]),
            Err(NotProof::NotEnrolled)
        );
        // Another device that claims the enrolled one's id.
        let stranger = Device::new(&page, b"one");
        assert_eq!(
            proven(&stranger.sign(&act), &page, &act, &keys),
            Err(NotProof::BadSignature)
        );
    }

    #[test]
    fn a_proof_made_anywhere_but_the_vaults_own_page_is_refused() {
        let (page, asked) = (page(), challenge(b"x"));
        let good = Device::new(&page, b"one");
        let keys = [enrolled(&good.enrol(&asked), &page, &asked).unwrap()];
        type Change = fn(&mut Device);
        let cases: [(Change, NotProof); 6] = [
            // The web app: the same host, so the same passkey, on its port.
            (
                |d| d.origin = "https://host.example.ts.net".into(),
                NotProof::WrongOrigin,
            ),
            (|d| d.extra = r#","crossOrigin":true"#, NotProof::Framed),
            (
                |d| d.extra = r#","topOrigin":"https://elsewhere.example""#,
                NotProof::Framed,
            ),
            (|d| d.host = "other.example".into(), NotProof::WrongHost),
            (|d| d.flags = PRESENT, NotProof::NotVerified),
            (|d| d.flags = VERIFIED, NotProof::NotVerified),
        ];
        let mut device = good;
        for (change, why) in cases {
            change(&mut device);
            assert_eq!(proven(&device.sign(&asked), &page, &asked, &keys), Err(why));
            assert_eq!(
                enrolled(&device.enrol(&asked), &page, &asked),
                Err(why),
                "and none is enrolled that way"
            );
            device.origin = page.origin().into();
            device.host = page.host().into();
            device.flags = PRESENT | VERIFIED;
            device.extra = "";
        }
        assert!(proven(&device.sign(&asked), &page, &asked, &keys).is_ok());
    }

    #[test]
    fn an_answer_that_was_changed_or_cut_short_is_refused() {
        let (page, asked) = (page(), challenge(b"x"));
        let device = Device::new(&page, b"one");
        let made = device.enrol(&asked);
        let keys = [enrolled(&made, &page, &asked).unwrap()];
        let signed = device.sign(&asked);
        // The counter is signed though it is not read.
        let mut changed = signed.clone();
        let mut bytes = decoded(&changed.authenticator_data).unwrap();
        bytes[36] ^= 1;
        changed.authenticator_data = URL_SAFE_NO_PAD.encode(bytes);
        assert_eq!(
            proven(&changed, &page, &asked, &keys),
            Err(NotProof::BadSignature)
        );
        // An enrolment's answer is no signature.
        let mut swapped = signed.clone();
        swapped.client_data = made.client_data.clone();
        assert_eq!(
            proven(&swapped, &page, &asked, &keys),
            Err(NotProof::WrongCeremony)
        );
        let whole = decoded(&made.authenticator_data).unwrap();
        for len in 0..whole.len() {
            let cut = Enrolment {
                client_data: made.client_data.clone(),
                authenticator_data: URL_SAFE_NO_PAD.encode(&whole[..len]),
            };
            assert!(enrolled(&cut, &page, &asked).is_err(), "{len} bytes");
        }
        // RS256 in place of ES256.
        let mut other = whole.clone();
        let at = other.len() - 77 + 4;
        assert_eq!(other[at], 0x26);
        other[at] = 0x39;
        let other = Enrolment {
            client_data: made.client_data,
            authenticator_data: URL_SAFE_NO_PAD.encode(other),
        };
        assert_eq!(enrolled(&other, &page, &asked), Err(NotProof::WrongKind));
    }

    #[test]
    fn a_page_is_an_origin_as_a_browser_writes_it() {
        for good in ["https://a.example", "https://a-b.example.ts.net:8445"] {
            assert_eq!(Page::parse(good).unwrap().origin(), good);
        }
        assert_eq!(page().host(), "host.example.ts.net");
        for bad in [
            "http://a.example",
            "https://a.example/",
            "https://a.example:443",
            "https://a.example:08445",
            "https://a.example:0",
            "https://a.example:70000",
            "https://A.example",
            "https://localhost",
            "https://100.64.0.1:8445",
            "https://user@a.example",
            "https://-a.example",
            "https://a..example",
            "https://",
        ] {
            assert!(Page::parse(bad).is_err(), "{bad}");
        }
    }
}
