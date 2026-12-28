//! One provider claim, first, with one aligned DMARC pass. Only the start
//! of a result can name a method. A comment, reason or property cannot.
//! Graph cannot prove that a second claim was not cut off.

use crate::accounts::Provider;
use crate::types::AuthenticationResults;

const INVALID: &str = "the authentication results could not be read";
const CLAIM: &str = "the first authentication result was not the provider's only claim";
const ALIGN: &str = "DMARC did not pass for the sender's domain";
pub(crate) const OUTLOOK: &str = "Outlook did not prove the headers were read whole";

pub(crate) fn authenticated(
    from: &str,
    results: Option<&[AuthenticationResults]>,
    provider: Provider,
) -> Result<(), &'static str> {
    if provider == Provider::Outlook {
        return Err(OUTLOOK);
    }
    let (_, address) = crate::google::gmail::parse_email_address(from);
    let (_, domain) = address
        .split_once('@')
        .ok_or("there was no single sender")?;
    let (first, rest) = results
        .and_then(|r| r.split_first())
        .ok_or("no authentication results")?;
    let provider = |r: &AuthenticationResults| {
        r.authserv_id
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case("mx.google.com"))
    };
    if !provider(first) || rest.iter().any(provider) {
        return Err(CLAIM);
    }
    if rest.iter().any(|r| r.authserv_id.is_none()) {
        return Err(INVALID);
    }
    let mut words = Words(first.value.as_str());
    if !words.word(true)?.eq_ignore_ascii_case("mx.google.com") {
        return Err(CLAIM);
    }
    if !words.take(';')?
        && (!words.word(false)?.bytes().all(|b| b.is_ascii_digit()) || !words.take(';')?)
    {
        return Err(INVALID);
    }
    let mut aligned = None;
    loop {
        let method = words.word(false)?;
        if words.take('/')? && !words.word(false)?.bytes().all(|b| b.is_ascii_digit()) {
            return Err(INVALID);
        }
        words.equals()?;
        let result = words.word(false)?;
        let mut named = None;
        while !words.empty()? && !words.0.starts_with(';') {
            let property = words.word(false)?;
            if !property.contains('.') && !property.eq_ignore_ascii_case("reason") {
                return Err(INVALID);
            }
            words.equals()?;
            let value = words.word(true)?;
            if property.eq_ignore_ascii_case("header.from") && named.replace(value).is_some() {
                return Err(INVALID);
            }
        }
        if method.eq_ignore_ascii_case("dmarc") {
            let pass = result.eq_ignore_ascii_case("pass")
                && named.is_some_and(|d| d.eq_ignore_ascii_case(domain));
            if aligned.replace(pass).is_some() {
                return Err(INVALID);
            }
        }
        if !words.take(';')? || words.empty()? {
            break;
        }
    }
    if aligned == Some(true) {
        Ok(())
    } else {
        Err(ALIGN)
    }
}

struct Words<'a>(&'a str);

impl<'a> Words<'a> {
    fn empty(&mut self) -> Result<bool, &'static str> {
        loop {
            self.0 = self.0.trim_start_matches([' ', '\t', '\r', '\n']);
            if !self.0.starts_with('(') {
                return Ok(self.0.is_empty());
            }
            self.delimited(')')?;
        }
    }

    fn delimited(&mut self, end: char) -> Result<&'a str, &'static str> {
        let text = &self.0[1..];
        let mut depth = 1;
        let mut chars = text.char_indices();
        while let Some((i, c)) = chars.next() {
            if c == '\\' {
                chars.next().ok_or(INVALID)?;
            } else if c == end {
                depth -= 1;
                if depth == 0 {
                    self.0 = &text[i + 1..];
                    return Ok(&text[..i]);
                }
            } else if end == ')' && c == '(' {
                depth += 1
            }
        }
        Err(INVALID)
    }

    fn take(&mut self, c: char) -> Result<bool, &'static str> {
        self.empty()?;
        if let Some(rest) = self.0.strip_prefix(c) {
            self.0 = rest;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn equals(&mut self) -> Result<(), &'static str> {
        self.take('=')?.then_some(()).ok_or(INVALID)
    }

    /// A value may hold a bare `=`, as a bulk sender's envelope address does.
    fn word(&mut self, value: bool) -> Result<&'a str, &'static str> {
        self.empty()?;
        if value && self.0.starts_with('"') {
            return self.delimited('"');
        }
        let end = self
            .0
            .find(|c: char| {
                c.is_whitespace()
                    || c.is_control()
                    || "();\"\\".contains(c)
                    || (!value && !c.is_ascii_alphanumeric() && !".-_".contains(c))
            })
            .unwrap_or(self.0.len());
        if end == 0 {
            return Err(INVALID);
        }
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        Ok(word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const FROM: &str = "Acme <login@acme.example>";
    const PASS: &str = "mx.google.com; dmarc=pass header.from=acme.example";

    fn check(from: &str, fields: &[&str], provider: Provider) -> Result<(), &'static str> {
        let results = fields
            .iter()
            .map(|v| AuthenticationResults::parse(v))
            .collect::<Vec<_>>();
        authenticated(from, Some(&results), provider)
    }

    #[test]
    fn one_aligned_provider_claim_first() {
        let gmail = |headers: &[&str]| check(FROM, headers, Provider::Google);
        let foreign = "mx.acme.example; dmarc=pass header.from=acme.example";
        assert!(gmail(&[PASS, foreign]).is_ok());
        assert!(gmail(&[]).is_err());
        assert!(gmail(&[foreign]).is_err());
        assert!(gmail(&[foreign, PASS]).is_err());
        assert!(gmail(&[PASS, PASS]).is_err());
        assert!(gmail(&[PASS, "mx.google.com; dmarc=fail"]).is_err());
        for from in [
            "",
            "one@acme.example,two@acme.example",
            "login@other.example",
        ] {
            assert!(check(from, &[PASS], Provider::Google).is_err());
        }
        let eop = "spf=pass; dmarc=pass header.from=acme.example; compauth=pass reason=100";
        assert_eq!(check(FROM, &[eop], Provider::Outlook), Err(OUTLOOK));
        assert_eq!(check(FROM, &[eop, eop], Provider::Outlook), Err(OUTLOOK));
    }

    #[test]
    fn only_a_result_counts() {
        let gmail = |s: &str| check(FROM, &[&format!("mx.google.com; {s}")], Provider::Google);
        assert!(gmail("dkim=pass header.i=@acme.example; spf=pass (x (; y)); dmarc (x) = pass (p=NONE) header.from=\"ACME.example\"").is_ok());
        assert!(gmail("spf=pass smtp.mailfrom=bounces+1-owner=acme.example@send.example; dmarc=pass header.from=acme.example").is_ok());
        for bad in [
            "dmarc=fail header.from=acme.example",
            "dmarc=pass header.from=other.example",
            "dmarc=pass (header.from=acme.example)",
            "dmarc=pass header.from=acme.example (",
            "dmarc=pass header.from=acme.example header.from=other.example",
            "dmarc=pass header.from=acme.example; dmarc=fail",
            "spf=pass (x (y); dmarc=pass header.from=acme.example)",
            "spf=pass reason=\"x; dmarc=pass header.from=acme.example\"",
            "spf=pass reason=dmarc=pass header.from=acme.example",
            "spf=pass header.dmarc=pass header.from=acme.example",
            "spf=pass reason=\"x; dmarc=pass header.from=acme.example",
        ] {
            assert!(gmail(bad).is_err(), "{bad}");
        }
    }
}
