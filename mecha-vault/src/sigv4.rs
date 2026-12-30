//! AWS's request signature, version 4: what goes on a request in place of
//! a secret. The secret is an HMAC key here and is on no wire.
//!
//! Checked against the two examples AWS publishes, and against a signature
//! its own client library made for a request of the shape the vault sends.

use crate::seal::Secret;
use crate::to_hex;
use ring::{digest, hmac};
use zeroize::Zeroizing;

/// Which key signs, and for where.
pub(crate) struct Scope<'a> {
    pub access_key_id: &'a str,
    pub region: &'a str,
    pub service: &'a str,
}

/// One request as it is signed. `headers` are all that are signed, `host`
/// and `x-amz-date` among them: lowercase names, in order, with values as
/// they will be sent.
pub(crate) struct Signed<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
}

/// Seconds since the epoch as AWS writes a time: `20150830T123600Z`.
pub(crate) fn stamp(secs: u64) -> String {
    // `2015-08-30 12:36 UTC`, less what it is written with.
    let shown = crate::words::date(secs);
    let digits: String = shown.chars().filter(char::is_ascii_digit).collect();
    format!("{}T{}{:02}Z", &digits[..8], &digits[8..], secs % 60)
}

fn mac(key: &[u8], text: &str) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), text.as_bytes())
}

fn sha256(bytes: &[u8]) -> String {
    to_hex(digest::digest(&digest::SHA256, bytes).as_ref())
}

/// The key a day's requests to one service are signed with.
fn day_key(secret: &Secret, day: &str, scope: &Scope<'_>) -> hmac::Tag {
    let mut first = Zeroizing::new(Vec::with_capacity(4 + secret.expose().len()));
    first.extend_from_slice(b"AWS4");
    first.extend_from_slice(secret.expose());
    let day = mac(&first, day);
    let region = mac(day.as_ref(), scope.region);
    let service = mac(region.as_ref(), scope.service);
    mac(service.as_ref(), "aws4_request")
}

/// The `Authorization` header for a request sent at `stamp`.
pub(crate) fn authorization(
    secret: &Secret,
    scope: &Scope<'_>,
    stamp: &str,
    request: &Signed<'_>,
) -> String {
    let headers: String = request
        .headers
        .iter()
        .map(|(name, value)| format!("{name}:{value}\n"))
        .collect();
    let names: Vec<&str> = request.headers.iter().map(|(name, _)| *name).collect();
    let names = names.join(";");
    let canonical = format!(
        "{}\n{}\n{}\n{headers}\n{names}\n{}",
        request.method,
        request.path,
        request.query,
        sha256(request.body)
    );
    let day = &stamp[..8];
    let within = format!("{day}/{}/{}/aws4_request", scope.region, scope.service);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{stamp}\n{within}\n{}",
        sha256(canonical.as_bytes())
    );
    let signature = mac(day_key(secret, day, scope).as_ref(), &to_sign);
    format!(
        "AWS4-HMAC-SHA256 Credential={}/{within}, SignedHeaders={names}, Signature={}",
        scope.access_key_id,
        to_hex(signature.as_ref())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The secret in AWS's published examples.
    fn example() -> Secret {
        Secret::new(b"wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_vec()).unwrap()
    }

    fn scope(service: &'static str) -> Scope<'static> {
        Scope {
            access_key_id: "AKIDEXAMPLE",
            region: "us-east-1",
            service,
        }
    }

    #[test]
    fn a_time_is_written_as_aws_writes_it() {
        assert_eq!(stamp(1_440_938_160), "20150830T123600Z");
        assert_eq!(stamp(1_440_938_160 + 7), "20150830T123607Z");
    }

    /// AWS's own worked examples: the day's key, and a whole request.
    #[test]
    fn the_published_examples_are_reproduced() {
        assert_eq!(
            to_hex(day_key(&example(), "20150830", &scope("iam")).as_ref()),
            "c4afb1cc5771d871763a393e44b703571b55cc28424d1a5e86da6ed3c154a4b9"
        );
        let request = Signed {
            method: "GET",
            path: "/",
            query: "Action=ListUsers&Version=2010-05-08",
            headers: &[
                (
                    "content-type",
                    "application/x-www-form-urlencoded; charset=utf-8",
                ),
                ("host", "iam.amazonaws.com"),
                ("x-amz-date", "20150830T123600Z"),
            ],
            body: b"",
        };
        let got = authorization(&example(), &scope("iam"), "20150830T123600Z", &request);
        assert_eq!(
            got,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/iam/aws4_request, \
             SignedHeaders=content-type;host;x-amz-date, \
             Signature=5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7"
        );
    }

    /// What botocore 1.34.46 makes of the request the vault sends.
    #[test]
    fn a_request_with_a_body_is_signed_as_awss_own_client_signs_it() {
        let request = Signed {
            method: "POST",
            path: "/",
            query: "",
            headers: &[
                ("content-type", "application/x-amz-json-1.0"),
                ("host", "invoicing.us-east-1.api.aws"),
                ("x-amz-date", "20150830T123600Z"),
                ("x-amz-target", "Invoicing.GetInvoicePDF"),
            ],
            body: br#"{"InvoiceId":"1107"}"#,
        };
        let got = authorization(
            &example(),
            &scope("invoicing"),
            "20150830T123600Z",
            &request,
        );
        assert!(
            got.ends_with(
                "Signature=45a4249a1d453aedda7c18221ba73a1878821f157aba13a13995d89861a0e269"
            ),
            "{got}"
        );
    }
}
