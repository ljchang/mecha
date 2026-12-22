//! One process-wide HTTP client, so the connection pool is shared instead of
//! a fresh TLS handshake per operation, plus retry with backoff: a 429 or a
//! 5xx from Google is usually a moment's congestion, and surfacing it as a
//! hard tool error made the model give up on transient weather.

use std::sync::OnceLock;
use std::time::Duration;

use crate::types::MailError;

pub fn client() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("building the shared HTTP client")
        })
        .clone()
}

/// Delivery POSTs are not idempotent. Keep redirects and implicit retries
/// off. Only the explicit policy below and token refresh on 401 may retry.
pub(crate) fn delivery() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .build()
                .expect("building delivery client")
        })
        .clone()
}

/// Whether this attempt should be retried, and after how long. Pure, so the
/// policy is testable without a network.
pub(crate) fn retry_after(status: Option<u16>, attempt: u32) -> Option<Duration> {
    const MAX_ATTEMPTS: u32 = 3;
    if attempt + 1 >= MAX_ATTEMPTS {
        return None;
    }
    match status {
        // 429 and 5xx are Google's weather; everything else is our request.
        Some(429) | Some(500..=599) | None => Some(Duration::from_millis(500 * 2u64.pow(attempt))),
        Some(_) => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Policy {
    Transient,
    Delivery,
}

impl Policy {
    fn response_delay(self, status: u16, attempt: u32, header: Option<&str>) -> Option<Duration> {
        if self == Self::Delivery && status != 429 {
            return None;
        }
        let backoff = retry_after(Some(status), attempt)?;
        if self == Self::Delivery {
            if let Some(delay) = header.and_then(provider_delay) {
                // Do not retry earlier than requested. A long wait risks
                // losing the definite refusal to the caller's timeout.
                return (delay <= Duration::from_secs(30)).then_some(delay);
            }
        }
        Some(backoff)
    }

    fn transport_delay(self, connect: bool, timeout: bool, attempt: u32) -> Option<Duration> {
        if self == Self::Delivery && (!connect || timeout) {
            return None;
        }
        retry_after(None, attempt)
    }
}

fn provider_delay(header: &str) -> Option<Duration> {
    let header = header.trim();
    if let Ok(seconds) = header.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let when = chrono::DateTime::parse_from_rfc2822(header).ok()?;
    Some(
        (when.to_utc() - chrono::Utc::now())
            .to_std()
            .unwrap_or_default(),
    )
}

/// Only a 429 or failure to open the connection proves the submission
/// was refused. A reset, timeout or 5xx may have followed delivery.
pub(crate) async fn send_delivery(
    builder: reqwest::RequestBuilder,
) -> Result<reqwest::Response, MailError> {
    send(builder, Policy::Delivery).await
}

pub async fn send_with_retry(
    builder: reqwest::RequestBuilder,
) -> Result<reqwest::Response, MailError> {
    send(builder, Policy::Transient).await
}

async fn send(
    builder: reqwest::RequestBuilder,
    policy: Policy,
) -> Result<reqwest::Response, MailError> {
    let mut attempt = 0;
    loop {
        let Some(request) = builder.try_clone() else {
            return Ok(builder.send().await?);
        };
        let result = request.send().await;
        let delay = match &result {
            Ok(resp) => policy.response_delay(
                resp.status().as_u16(),
                attempt,
                resp.headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok()),
            ),
            Err(e) => policy.transport_delay(e.is_connect(), e.is_timeout(), attempt),
        };
        let Some(delay) = delay else {
            return Ok(result?);
        };
        drop(result);
        tracing::debug!("retrying mail request in {delay:?}");
        tokio::time::sleep(delay).await;
        attempt += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_delivery_retries_only_definite_refusals_with_a_bound() {
        let p = Policy::Delivery;
        assert_eq!(
            p.response_delay(429, 0, Some("7")),
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            p.response_delay(429, 1, Some("bad")),
            Some(Duration::from_secs(1))
        );
        assert_eq!(p.response_delay(429, 2, Some("0")), None);
        assert_eq!(p.response_delay(429, 0, Some("3600")), None);
        assert_eq!(
            provider_delay("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(Duration::ZERO)
        );
        assert_eq!(
            p.transport_delay(true, false, 0),
            Some(Duration::from_millis(500))
        );
        assert_eq!(
            p.transport_delay(true, false, 1),
            Some(Duration::from_secs(1))
        );
        assert_eq!(p.transport_delay(true, false, 2), None);
        for status in [200, 302, 401, 408, 500, 502, 503, 504] {
            assert_eq!(p.response_delay(status, 0, Some("1")), None);
        }
        for (connect, timeout) in [(false, false), (false, true), (true, true)] {
            assert_eq!(p.transport_delay(connect, timeout, 0), None);
        }
        assert!(Policy::Transient.response_delay(503, 0, None).is_some());
    }

    #[test]
    fn transient_statuses_retry_with_growing_delays_then_stop() {
        assert!(retry_after(Some(429), 0).is_some());
        assert!(retry_after(Some(503), 0).is_some());
        assert!(
            retry_after(None, 0).is_some(),
            "transport errors are transient too"
        );
        assert!(retry_after(Some(429), 0) < retry_after(Some(429), 1));
        assert_eq!(retry_after(Some(429), 2), None, "three attempts total");
    }

    #[test]
    fn client_errors_never_retry() {
        for status in [400, 401, 403, 404] {
            assert_eq!(retry_after(Some(status), 0), None, "{status} is our fault");
        }
    }
}
