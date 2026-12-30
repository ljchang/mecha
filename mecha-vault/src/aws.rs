//! AWS's invoices: two operations of one service, asked for by code.
//!
//! Every operation of an AWS service is a `POST` to `/` with the operation
//! named in a header, so the list of requests an entry holds cannot say
//! which ones a key is for. **What says it is here**: [`LIST`] and
//! [`FILE`] are the only operations the vault signs, and no caller names
//! one. The key's own policy at AWS should allow the same two.
//!
//! That is why this is code, where another vendor is a definition alone. A
//! definition still says whose invoices, which key, which host a file may
//! be on, and what its charges are called.

use crate::attach::{self, Answer};
use crate::definition::{plain_segment, Aws};
use crate::entry::{Digest, Handle, Method};
use crate::fetch::{cents, FetchLimits, Invoice, NotFetched, Period, MAX_INVOICES};
use crate::service::{NotSent, Service};
use crate::sigv4::Scope;
use serde_json::{json, Value};

/// Lists a month's invoices.
pub const LIST: &str = "Invoicing.ListInvoiceSummaries";
/// Gives a link to one invoice's file.
pub const FILE: &str = "Invoicing.GetInvoicePDF";

/// The service is in one region, whatever the account uses.
const REGION: &str = "us-east-1";
const SERVICE: &str = "invoicing";
/// The most pages of a month's list, a hundred to a page.
const MAX_PAGES: u32 = 5;

/// Why AWS refused, from the name it gives the error. The names are a
/// closed list here, so nothing AWS wrote is repeated.
fn refused(answer: &Answer) -> NotFetched {
    let named = serde_json::from_slice::<Value>(&answer.body)
        .ok()
        .and_then(|v| Some(v.get("__type")?.as_str()?.to_string()))
        .unwrap_or_default();
    NotFetched::AwsRefused(match named.rsplit('#').next().unwrap_or_default() {
        "AccessDeniedException" => {
            "the key may not read invoices; its policy, or the account's setting that lets \
             users see billing, does not allow it"
        }
        "UnrecognizedClientException" | "InvalidClientTokenId" => {
            "it does not know the access key id"
        }
        "InvalidSignatureException" | "SignatureDoesNotMatch" => {
            "the secret is not that access key's, or this machine's clock is wrong"
        }
        "ThrottlingException" => "too many requests; try again later",
        "ResourceNotFoundException" => "it has no such account or invoice",
        "ValidationException" => "it does not take the request as it was made",
        _ => return NotFetched::ListStatus(answer.status),
    })
}

struct Found {
    id: String,
    amount_cents: Option<i64>,
}

/// One page of a month's list: the invoices on it, and where the next page
/// starts.
fn read_page(period: Period, body: &[u8]) -> Result<(Vec<Found>, Option<String>), NotFetched> {
    let odd = NotFetched::ListUnreadable;
    let page: Value = serde_json::from_slice(body).map_err(|_| odd("it is not JSON"))?;
    let items = page
        .get("InvoiceSummaries")
        .and_then(Value::as_array)
        .ok_or(odd("there is no list where it says"))?;
    let mut found = Vec::new();
    for item in items {
        let number = |at: &str| item.pointer(at).and_then(Value::as_u64);
        let month = number("/BillingPeriod/Year")
            .zip(number("/BillingPeriod/Month"))
            .and_then(|(y, m)| Period::new(y.try_into().ok()?, m.try_into().ok()?).ok())
            .ok_or(odd("an invoice has no month where it says"))?;
        if month != period {
            return Err(odd("it holds an invoice for another month"));
        }
        // A receipt or a seller's statement is not an invoice. A kind that
        // is not known might be one.
        let credit = match item.get("InvoiceType").and_then(Value::as_str) {
            Some("INVOICE") => false,
            Some("CREDIT_MEMO") => true,
            Some("PAYMENT_RECEIPT" | "SETTLEMENT_STATEMENT" | "SETTLEMENT_STATEMENT_CREDIT") => {
                continue
            }
            _ => return Err(odd("it holds a document of a kind this does not know")),
        };
        let id = item
            .get("InvoiceId")
            .and_then(Value::as_str)
            .filter(|id| plain_segment(id))
            .ok_or(odd("an invoice's id is not a plain path segment"))?;
        // What the card is charged; then what it is billed in. A credit's
        // sign is not documented, so its total is not read.
        let amount_cents = ["/PaymentCurrencyAmount", "/BaseCurrencyAmount"]
            .iter()
            .find_map(|at| item.pointer(&format!("{at}/TotalAmount")))
            .filter(|_| !credit)
            .and_then(cents);
        found.push(Found {
            id: id.to_string(),
            amount_cents,
        });
    }
    let next = page.get("NextToken").and_then(Value::as_str);
    Ok((found, next.filter(|n| !n.is_empty()).map(str::to_string)))
}

/// The link to one invoice's file.
fn read_link(id: &str, body: &[u8]) -> Result<String, NotFetched> {
    let odd = NotFetched::ListUnreadable;
    let answer: Value =
        serde_json::from_slice(body).map_err(|_| odd("a file's answer is not JSON"))?;
    let of = |at: &str| answer.pointer(at).and_then(Value::as_str);
    if of("/InvoicePDF/InvoiceId") != Some(id) {
        return Err(odd("a file's answer is for another invoice"));
    }
    of("/InvoicePDF/DocumentUrl")
        .map(str::to_string)
        .ok_or(odd("an invoice has no file"))
}

impl Service {
    pub(crate) async fn fetch_aws(
        &self,
        net: &attach::Net,
        handle: &Handle,
        approved_for: &Digest,
        aws: &Aws,
        period: Period,
        limits: &FetchLimits,
    ) -> Result<Vec<Invoice>, NotFetched> {
        let scope = Scope {
            access_key_id: &aws.access_key_id,
            region: REGION,
            service: SERVICE,
        };
        let not_sent = |why| NotFetched::NotSent(NotSent::Request(why));
        // One signed request; the entry comes back with its answer, for the
        // link that may be in it. The store is asked each time.
        let ask = |operation: &'static str, body: Value| {
            let scope = &scope;
            async move {
                let (entry, secret) = self
                    .taken(handle, approved_for, Method::Post, "/")
                    .map_err(NotFetched::NotSent)?;
                let body = body.to_string();
                let answer = attach::signed(
                    net,
                    &entry,
                    &secret,
                    scope,
                    (operation, body.as_bytes()),
                    (self.now)(),
                    &limits.list,
                )
                .await
                .map_err(not_sent)?;
                match answer.status {
                    200 => Ok((entry, answer.body)),
                    _ => Err(refused(&answer)),
                }
            }
        };

        let mut found: Vec<Found> = Vec::new();
        let mut next: Option<String> = None;
        for page in 1.. {
            let mut body = json!({
                "Selector": {"ResourceType": "ACCOUNT_ID", "Value": aws.account},
                "Filter": {"BillingPeriod": {"Month": period.month(), "Year": period.year()}},
                "MaxResults": 100,
            });
            if let Some(next) = &next {
                body["NextToken"] = json!(next);
            }
            let (_, answer) = ask(LIST, body).await?;
            let (more, after) = read_page(period, &answer)?;
            for invoice in more {
                if !found.iter().any(|kept| kept.id == invoice.id) {
                    found.push(invoice);
                }
            }
            if found.len() > MAX_INVOICES {
                return Err(NotFetched::TooMany { found: found.len() });
            }
            if after.is_none() {
                break;
            }
            // Part of a month is not handed over as the month.
            if page == MAX_PAGES {
                return Err(NotFetched::ListNotReadWhole { pages: MAX_PAGES });
            }
            next = after;
        }

        let mut invoices = Vec::with_capacity(found.len());
        for Found { id, amount_cents } in found {
            let (entry, answer) = ask(FILE, json!({ "InvoiceId": id })).await?;
            let url = read_link(&id, &answer)?;
            let file = attach::link(net, &entry, &url, &limits.file)
                .await
                .map_err(not_sent)?;
            if file.status != 200 {
                let status = file.status;
                return Err(NotFetched::FileStatus { id, status });
            }
            if !file.body.starts_with(b"%PDF-") {
                return Err(NotFetched::NotAPdf { id });
            }
            invoices.push(Invoice {
                id,
                period,
                amount_cents,
                file: file.body,
            });
        }
        Ok(invoices)
    }
}

#[cfg(test)]
mod tests;
