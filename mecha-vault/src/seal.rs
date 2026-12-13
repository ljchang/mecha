//! The key, a secret, and the seal between them.
//!
//! A value is sealed with ChaCha20-Poly1305 under a key derived from the
//! vault's key, with the entry's binding as associated data. The binding
//! is not secret and is not stored beside the ciphertext: it is computed
//! again from the entry's fields each time, so a ciphertext opens only for
//! the entry it was sealed for, with every field as it was.

use crate::entry::{Digest, Invalid};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::hkdf::{Salt, HKDF_SHA256};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;
use zeroize::Zeroizing;

const KEY_LEN: usize = 32;
/// The longest secret an entry holds. A password, a seed and a token are
/// each far under it; a private key in PEM is the reason it is this large.
pub const MAX_SECRET: usize = 8192;
/// A sealed value's length says only which multiple of this the secret
/// fits in, so a file's size does not give a password's length away.
const PAD_TO: usize = 256;

/// The vault's key. Thirty-two bytes that arrive from outside this crate:
/// on Linux, the credential the service's unit is given.
///
/// It does not print, serialize or clone, and its bytes are wiped when it
/// is dropped. Keys this crate derives from it are held by `ring`, which
/// does not wipe; a process that can read the vault's memory is outside
/// what any of this protects against.
pub struct Key(Zeroizing<[u8; KEY_LEN]>);

impl Key {
    /// Exactly thirty-two bytes. A file of another length is not a key
    /// that needs trimming; it is the wrong file.
    pub fn from_bytes(bytes: &[u8]) -> Result<Key, Invalid> {
        let Ok(key) = <[u8; KEY_LEN]>::try_from(bytes) else {
            return Err(Invalid(format!(
                "the vault's key is {KEY_LEN} bytes, and this is {}",
                bytes.len()
            )));
        };
        Ok(Key(Zeroizing::new(key)))
    }

    /// A new key from the system's random source.
    pub fn generate() -> Result<Key, Invalid> {
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        SystemRandom::new()
            .fill(key.as_mut())
            .map_err(|_| Invalid("the system gave no random bytes".into()))?;
        Ok(Key(key))
    }

    /// Reads a key from a file. The path is in the error and the content
    /// never is.
    pub fn read(path: &Path) -> Result<Key, Invalid> {
        let bytes = Zeroizing::new(
            std::fs::read(path)
                .map_err(|e| Invalid(format!("cannot read the key at {}: {e}", path.display())))?,
        );
        Key::from_bytes(&bytes).map_err(|e| Invalid(format!("{}: {e}", path.display())))
    }

    /// The key values are sealed under. Derived, so a later use of the
    /// vault's key for something else is not the same key twice.
    fn sealing(&self) -> LessSafeKey {
        let prk = Salt::new(HKDF_SHA256, b"mecha-vault").extract(self.0.as_ref());
        let okm = prk
            .expand(&[b"seal v1"], &CHACHA20_POLY1305)
            .expect("a key's length is one HKDF can give");
        LessSafeKey::new(UnboundKey::from(okm))
    }
}

impl Key {
    /// The key the vault marks its own records with, so that a file in
    /// its directory is known to be one it wrote. Derived, like the
    /// sealing key, and for this alone.
    fn marking(&self) -> hmac::Key {
        let prk = Salt::new(HKDF_SHA256, b"mecha-vault").extract(self.0.as_ref());
        let okm = prk
            .expand(&[b"mark v1"], hmac::HMAC_SHA256)
            .expect("a key's length is one HKDF can give");
        hmac::Key::from(okm)
    }

    /// A mark over `record` that only a holder of this key can make.
    pub(crate) fn mark(&self, record: &[u8]) -> String {
        crate::to_hex(hmac::sign(&self.marking(), record).as_ref())
    }

    /// Whether `mark` is this key's mark over `record`. Compared in
    /// constant time, by `ring`.
    pub(crate) fn marked(&self, record: &[u8], mark: &str) -> bool {
        crate::from_hex(mark)
            .is_some_and(|mark| hmac::verify(&self.marking(), record, &mark).is_ok())
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

/// A value on its way into the vault. Nothing public reads one back: it
/// does not print, serialize or clone, and it is wiped when dropped.
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    /// Takes the bytes as typed. Empty is refused, since an empty secret
    /// is a mistake at the keyboard that would otherwise be stored.
    pub fn new(bytes: Vec<u8>) -> Result<Secret, Invalid> {
        let bytes = Zeroizing::new(bytes);
        if bytes.is_empty() {
            return Err(Invalid("a secret has at least one byte".into()));
        }
        if bytes.len() > MAX_SECRET {
            return Err(Invalid(format!("a secret is at most {MAX_SECRET} bytes")));
        }
        Ok(Secret(bytes))
    }

    /// For the code that uses a secret, which is in this crate and nowhere
    /// else.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// A sealed value as it is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sealed {
    nonce: String,
    ciphertext: String,
}

/// The seal did not open: the key is another machine's, the ciphertext was
/// altered, or the entry's fields are not the ones it was sealed for. The
/// cipher cannot say which, and so neither does this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Broken;

fn aad(binding: &Digest) -> Vec<u8> {
    let mut out = b"mecha-vault seal v1".to_vec();
    out.extend_from_slice(&binding.0);
    out
}

pub(crate) fn seal(key: &Key, binding: &Digest, secret: &Secret) -> Result<Sealed, Invalid> {
    // A random nonce under one key is safe for far more values than a
    // vault will ever hold (2^32 seals for a one in 2^32 chance of a
    // repeat), and needs no counter to keep on disk and get wrong.
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| Invalid("the system gave no random bytes".into()))?;

    // Two bytes of length, the secret, then zeros up to the next multiple.
    let framed = 2 + secret.0.len();
    let mut buf = Zeroizing::new(Vec::with_capacity(framed.next_multiple_of(PAD_TO) + 16));
    buf.extend_from_slice(&(secret.0.len() as u16).to_be_bytes());
    buf.extend_from_slice(&secret.0);
    buf.resize(framed.next_multiple_of(PAD_TO), 0);

    key.sealing()
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(binding)),
            &mut *buf,
        )
        .map_err(|_| Invalid("the value could not be sealed".into()))?;
    Ok(Sealed {
        nonce: crate::to_hex(&nonce),
        ciphertext: crate::to_hex(&buf),
    })
}

pub(crate) fn unseal(key: &Key, binding: &Digest, sealed: &Sealed) -> Result<Secret, Broken> {
    let nonce = crate::from_hex(&sealed.nonce)
        .and_then(|n| <[u8; NONCE_LEN]>::try_from(n).ok())
        .ok_or(Broken)?;
    let mut buf = Zeroizing::new(crate::from_hex(&sealed.ciphertext).ok_or(Broken)?);
    let plain = key
        .sealing()
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(binding)),
            &mut buf,
        )
        .map_err(|_| Broken)?;
    // What follows was authenticated, so a frame that does not parse is a
    // bug in `seal` and not an attack; it is refused the same way.
    let (len, rest) = plain.split_first_chunk::<2>().ok_or(Broken)?;
    let len = u16::from_be_bytes(*len) as usize;
    // `buf` is wiped when it drops, and the copy goes straight into a
    // `Secret`, which wipes its own.
    Secret::new(rest.get(..len).ok_or(Broken)?.to_vec()).map_err(|_| Broken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> Key {
        Key::from_bytes(&[byte; 32]).unwrap()
    }

    const A: Digest = Digest([1; 32]);
    const B: Digest = Digest([2; 32]);

    #[test]
    fn a_sealed_value_opens_for_its_key_and_its_binding() {
        let sealed = seal(
            &key(1),
            &A,
            &Secret::new(b"hunter2-canary".to_vec()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            unseal(&key(1), &A, &sealed).unwrap().expose(),
            b"hunter2-canary"
        );
    }

    #[test]
    fn another_key_another_binding_or_an_altered_file_does_not_open_it() {
        let sealed = seal(
            &key(1),
            &A,
            &Secret::new(b"hunter2-canary".to_vec()).unwrap(),
        )
        .unwrap();
        assert_eq!(unseal(&key(2), &A, &sealed).unwrap_err(), Broken);
        assert_eq!(unseal(&key(1), &B, &sealed).unwrap_err(), Broken);

        // Every hex digit of the ciphertext and the nonce, flipped in turn.
        for field in ["ciphertext", "nonce"] {
            let original = if field == "nonce" {
                &sealed.nonce
            } else {
                &sealed.ciphertext
            };
            for i in 0..original.len() {
                let mut text = original.clone().into_bytes();
                text[i] = if text[i] == b'0' { b'1' } else { b'0' };
                let text = String::from_utf8(text).unwrap();
                if &text == original {
                    continue;
                }
                let mut altered = sealed.clone();
                if field == "nonce" {
                    altered.nonce = text;
                } else {
                    altered.ciphertext = text;
                }
                assert!(unseal(&key(1), &A, &altered).is_err(), "{field} digit {i}");
            }
        }
        for junk in ["", "zz", "abc", "AB"] {
            let mut altered = sealed.clone();
            altered.ciphertext = junk.into();
            assert!(unseal(&key(1), &A, &altered).is_err(), "{junk:?}");
        }
    }

    #[test]
    fn the_value_is_not_in_what_is_stored_and_its_length_is_hidden() {
        let secret = b"hunter2-canary";
        let sealed = seal(&key(1), &A, &Secret::new(secret.to_vec()).unwrap()).unwrap();
        let stored = serde_json::to_string(&sealed).unwrap();
        assert!(!stored.contains("hunter2"));
        assert!(!stored.contains(&crate::to_hex(secret)));

        // One byte and two hundred bytes store at the same size; the tag
        // is sixteen bytes and each byte is two hex digits.
        let short = seal(&key(1), &A, &Secret::new(vec![b'x'; 1]).unwrap()).unwrap();
        let long = seal(&key(1), &A, &Secret::new(vec![b'x'; 200]).unwrap()).unwrap();
        assert_eq!(short.ciphertext.len(), (PAD_TO + 16) * 2);
        assert_eq!(long.ciphertext.len(), short.ciphertext.len());
        // The same value sealed twice is two different files.
        let again = seal(&key(1), &A, &Secret::new(vec![b'x'; 1]).unwrap()).unwrap();
        assert_ne!(short, again);
    }

    #[test]
    fn every_length_a_secret_can_have_comes_back_whole() {
        for len in [
            1,
            2,
            PAD_TO - 3,
            PAD_TO - 2,
            PAD_TO - 1,
            PAD_TO,
            PAD_TO + 1,
            MAX_SECRET,
        ] {
            let value: Vec<u8> = (0..len).map(|i| (i % 251) as u8 + 1).collect();
            let sealed = seal(&key(3), &A, &Secret::new(value.clone()).unwrap()).unwrap();
            assert_eq!(
                unseal(&key(3), &A, &sealed).unwrap().expose(),
                value,
                "{len}"
            );
        }
        assert!(Secret::new(Vec::new()).is_err());
        assert!(Secret::new(vec![0; MAX_SECRET + 1]).is_err());
    }

    #[test]
    fn a_key_is_thirty_two_bytes_and_neither_it_nor_a_secret_prints() {
        assert!(Key::from_bytes(&[0; 31]).is_err());
        assert!(Key::from_bytes(&[0; 33]).is_err());
        assert!(Key::from_bytes(b"").is_err());
        assert_eq!(format!("{:?}", key(9)), "Key(..)");
        let secret = Secret::new(b"hunter2-canary".to_vec()).unwrap();
        assert_eq!(format!("{secret:?}"), "Secret(..)");

        // A key file of the wrong length names the file and not its bytes.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        std::fs::write(&path, b"canary-key-material").unwrap();
        let err = Key::read(&path).unwrap_err().to_string();
        assert!(err.contains("key") && !err.contains("canary"), "{err}");
        std::fs::write(&path, [5u8; 32]).unwrap();
        assert!(Key::read(&path).is_ok());
    }

    #[test]
    fn a_mark_is_one_keys_over_one_record() {
        let mark = key(1).mark(b"record");
        assert!(key(1).marked(b"record", &mark));
        assert!(!key(2).marked(b"record", &mark));
        assert!(!key(1).marked(b"another record", &mark));
        for junk in ["", "zz", &mark[2..], &mark.to_uppercase()] {
            assert!(!key(1).marked(b"record", junk), "{junk:?}");
        }
        // The mark is not the sealing key's work in another coat: the two
        // are derived apart, so neither is the other's.
        assert_ne!(mark, key(1).mark(b"recorD"));
    }

    #[test]
    fn two_generated_keys_differ() {
        let a = Key::generate().unwrap();
        let b = Key::generate().unwrap();
        assert_ne!(*a.0, *b.0);
    }
}
