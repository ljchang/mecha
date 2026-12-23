//! The six-digit code a `totp_seed` entry stands for (RFC 6238). The code
//! is typed into a page and the seed never is (docs/VAULT-DESIGN.md §3).

use ring::hmac;
use zeroize::Zeroizing;

/// The least a seed holds. Shorter is a code that was pasted, or half of a
/// seed, and either would give wrong codes for ever.
const LEAST: usize = 10;

pub struct Seed {
    key: Zeroizing<Vec<u8>>,
    hash: hmac::Algorithm,
    digits: u32,
    period: u64,
}

impl Seed {
    /// A site's "setup key", or the whole `otpauth://totp/` address its
    /// picture holds, which can ask for other than the usual six digits
    /// every thirty seconds.
    pub fn parse(text: &str) -> Result<Seed, &'static str> {
        let text = text.trim();
        let mut seed = Seed {
            key: Zeroizing::default(),
            hash: hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            digits: 6,
            period: 30,
        };
        let Some(rest) = text.strip_prefix("otpauth://") else {
            seed.key = base32(text)?;
            return Ok(seed);
        };
        let query = rest.strip_prefix("totp/").and_then(|r| r.split_once('?'));
        let (_, query) = query.ok_or("that is not the address of a time-based code")?;
        for pair in query.split('&') {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            match name.to_ascii_lowercase().as_str() {
                "secret" => seed.key = base32(value)?,
                "digits" => {
                    seed.digits = match value {
                        "6" => 6,
                        "7" => 7,
                        "8" => 8,
                        _ => return Err("its codes have a length this cannot make"),
                    }
                }
                "period" => {
                    let period = value.parse().ok().filter(|p| (15..=300).contains(p));
                    seed.period = period.ok_or("its codes last a time this cannot keep")?;
                }
                "algorithm" => {
                    seed.hash = match value.to_ascii_uppercase().as_str() {
                        "SHA1" => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
                        "SHA256" => hmac::HMAC_SHA256,
                        "SHA512" => hmac::HMAC_SHA512,
                        _ => return Err("its codes are made in a way this cannot"),
                    }
                }
                _ => {}
            }
        }
        if seed.key.is_empty() {
            return Err("there is no secret in that address");
        }
        Ok(seed)
    }

    /// The code at `now`, seconds since 1970.
    pub fn code(&self, now: u64) -> Zeroizing<String> {
        let key = hmac::Key::new(self.hash, &self.key);
        let tag = hmac::sign(&key, &(now / self.period).to_be_bytes());
        let tag = tag.as_ref();
        let at = usize::from(tag[tag.len() - 1] & 15);
        let four = [tag[at] & 0x7f, tag[at + 1], tag[at + 2], tag[at + 3]];
        let code = u32::from_be_bytes(four) % 10u32.pow(self.digits);
        Zeroizing::new(format!("{code:0width$}", width = self.digits as usize))
    }

    /// How long the code at `now` is still good for. One about to end is
    /// worth waiting out.
    pub fn left(&self, now: u64) -> u64 {
        self.period - now % self.period
    }
}

fn base32(text: &str) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut out = Zeroizing::new(Vec::with_capacity(text.len()));
    let (mut held, mut bits) = (0u32, 0);
    // Shown in groups, and in either case; `%3D` is a padding sign in an
    // address.
    let text = text.trim_end_matches("%3D").trim_end_matches("%3d");
    for c in text.trim_end_matches('=').bytes() {
        let five = match c.to_ascii_uppercase() {
            c @ b'A'..=b'Z' => c - b'A',
            c @ b'2'..=b'7' => c - b'2' + 26,
            b' ' | b'-' => continue,
            _ => return Err("that is not a setup key: it has letters and the digits 2 to 7"),
        };
        held = (held << 5 | u32::from(five)) & 0xfff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    if out.len() < LEAST {
        return Err("that is too short to be a setup key");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238, appendix B.
    #[test]
    fn the_codes_are_the_standards_own() {
        let sha1 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        let sha256 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA";
        let of = |alg: &str, key: &str| {
            Seed::parse(&format!(
                "otpauth://totp/Acme:me?secret={key}&algorithm={alg}&digits=8&issuer=Acme"
            ))
            .unwrap()
        };
        for (now, one, two) in [
            (59, "94287082", "46119246"),
            (1111111109, "07081804", "68084774"),
            (20000000000, "65353130", "77737706"),
        ] {
            assert_eq!(*of("SHA1", sha1).code(now), one);
            assert_eq!(*of("SHA256", sha256).code(now), two);
        }
        let plain = Seed::parse(" gezd gnbv gy3t qojq gezd gnbv gy3t qojq ").unwrap();
        assert_eq!(*plain.code(59), "287082");
        assert_eq!((plain.left(59), plain.left(60)), (1, 30));
    }

    #[test]
    fn what_is_not_a_seed_is_refused() {
        for not in [
            "",
            "123456",
            "GEZDGNBV",
            "GEZDGNBVGY3TQOJQ1",
            "otpauth://hotp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ",
            "otpauth://totp/x?issuer=Acme",
            "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=4",
            "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&period=0",
        ] {
            assert!(Seed::parse(not).is_err(), "{not}");
        }
    }
}
