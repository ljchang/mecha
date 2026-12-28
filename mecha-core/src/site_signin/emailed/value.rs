//! The vault and the harness each check the value against the signed rule.
//! Compare whole decoded segments. Refuse ambiguous separators, traversal
//! and double encoding before a URL parser can change the spelling.

use super::Wants;

fn path(raw: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = raw.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut digit = || (bytes.next()? as char).to_digit(16);
            let decoded = (digit()? * 16 + digit()?) as u8;
            if matches!(decoded, b'/' | b'%') {
                return None;
            }
            out.push(decoded);
        } else {
            out.push(b);
        }
    }
    let text = String::from_utf8(out).ok()?;
    (text.starts_with('/')
        && !text.contains(['\\', '?', '#'])
        && !text.contains(char::is_control)
        && !text.split('/').any(|s| matches!(s, "." | "..")))
    .then_some(text)
}

impl Wants {
    pub(crate) fn accepts(&self, value: &str) -> bool {
        match self {
            Self::Code { length, digits } => {
                (4..=10).contains(length)
                    && value.len() == *length as usize
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (!digits && b.is_ascii_alphabetic()))
                    // Otherwise every word of that length is a code.
                    && value.bytes().any(|b| b.is_ascii_digit())
            }
            Self::Link { host, path: prefix } => {
                if value.len() > 8192
                    || value.contains(['\\', ' '])
                    || value.contains(char::is_control)
                {
                    return false;
                }
                let Some((scheme, rest)) = value.split_once("://") else {
                    return false;
                };
                let Some((authority, tail)) = rest
                    .split(['?', '#'])
                    .next()
                    .unwrap_or_default()
                    .split_once('/')
                else {
                    return false;
                };
                if !scheme.eq_ignore_ascii_case("https")
                    || authority.is_empty()
                    || authority.contains('@')
                {
                    return false;
                }
                let Ok(url) = reqwest::Url::parse(value) else {
                    return false;
                };
                if url.host_str() != Some(host) || url.port().is_some() {
                    return false;
                }
                let Some(got) = path(&format!("/{tail}")) else {
                    return false;
                };
                let prefix = prefix.trim_end_matches('/');
                !prefix.is_empty()
                    && got
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_stated_code() {
        let digits = Wants::Code {
            length: 6,
            digits: true,
        };
        assert!(digits.accepts("023456"));
        for bad in ["12345", "1234567", "A23456", "1 3456", "12-456"] {
            assert!(!digits.accepts(bad));
        }
        let mixed = Wants::Code {
            length: 6,
            digits: false,
        };
        assert!(!mixed.accepts("ABCDEF"));
        assert!(mixed.accepts("A2345z"));
        assert!(!mixed.accepts("A2345!"));
    }

    #[test]
    fn only_the_signed_host_and_path() {
        let rule = Wants::Link {
            host: "acme.example".into(),
            path: "/login".into(),
        };
        assert!(rule.accepts("https://acme.example/login?x=1"));
        assert!(rule.accepts("https://acme.example:443/l%6Fgin/start"));
        for bad in [
            "https://other.acme.example/login",
            "https://acme.example/logins",
            "https://acme.example/else",
            "https://acme.example/login/../else",
            "https://acme.example/login/x/../here",
            "https://acme.example/login/%2E./else",
            "https://acme.example/login/a%2fb",
            "https://acme.example/login/a%5Cb",
            "https://acme.example/login/%252f",
            "https://user@acme.example/login",
            "https://@acme.example/login",
            "http://acme.example/login",
            "https://acme.example:444/login",
        ] {
            assert!(!rule.accepts(bad), "{bad}");
        }
    }
}
