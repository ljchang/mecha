use super::*;
use crate::definition::tests::SIGNS;
use crate::fetch::Which;
use crate::lookup::tests::{add, service, vendor, written, Vendor, CANARY};
use crate::seal::Secret;
use crate::sigv4::{authorization, Signed};

fn november() -> Period {
    Period::parse("2026-11").unwrap()
}

fn invoice(id: &str, kind: &str, total: &str) -> Value {
    json!({
        "AccountId": "123456789012", "InvoiceId": id, "InvoiceType": kind,
        "BillingPeriod": {"Month": 11, "Year": 2026}, "IssuedDate": 1.7e9,
        "BaseCurrencyAmount": {"TotalAmount": "1.00", "CurrencyCode": "USD"},
        "PaymentCurrencyAmount": {"TotalAmount": total, "CurrencyCode": "USD"},
    })
}

fn header<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let head = text.split("\r\n\r\n").next().unwrap();
    head.lines()
        .find_map(|l| l.strip_prefix(&format!("{name}: ")))
}

/// AWS as the vault meets it, and its file store: a request whose signature
/// is not the one its own headers and body give is refused as AWS refuses
/// it. `list` answers a page, given what was asked.
async fn aws(list: impl Fn(&Value) -> Value + Send + Sync + 'static) -> Vendor {
    vendor(move |text, _| {
        let host = header(text, "host").unwrap();
        if host.starts_with("us.files.example.com") {
            return (200, "%PDF-1.7 a file".into());
        }
        let body = text.split_once("\r\n\r\n").unwrap().1;
        let stamp = header(text, "x-amz-date").unwrap();
        let target = header(text, "x-amz-target").unwrap();
        let want = authorization(
            &Secret::new(CANARY.as_bytes().to_vec()).unwrap(),
            &Scope {
                access_key_id: "AKIAEXAMPLE1234567",
                region: "us-east-1",
                service: "invoicing",
            },
            stamp,
            &Signed {
                method: "POST",
                path: "/",
                query: "",
                headers: &[
                    ("content-type", header(text, "content-type").unwrap()),
                    ("host", host),
                    ("x-amz-date", stamp),
                    ("x-amz-target", target),
                ],
                body: body.as_bytes(),
            },
        );
        if header(text, "authorization") != Some(want.as_str()) {
            return (
                400,
                r#"{"__type":"com.amazon.coral.service#InvalidSignatureException"}"#.into(),
            );
        }
        let asked: Value = serde_json::from_str(body).unwrap();
        let port = host.rsplit(':').next().unwrap();
        let answer = match target {
            LIST => list(&asked),
            FILE => json!({"InvoicePDF": {
                "InvoiceId": asked["InvoiceId"],
                "DocumentUrl": format!("http://us.files.example.com:{port}/a%2Fb.pdf?X-Sig=a%2Bb&e=60"),
            }}),
            _ => json!({}),
        };
        (200, answer.to_string())
    })
    .await
}

async fn fetched(port: u16, edit: impl FnOnce(&mut Value)) -> Result<Vec<Invoice>, NotFetched> {
    let tmp = tempfile::tempdir().unwrap();
    let (s, definition) = service(tmp.path(), &written(SIGNS, port, edit));
    add(&s, &definition, true);
    let december = Period::parse("2026-12").unwrap();
    // Charged in December, by this definition, is November's invoice.
    s.fetch_bounded("acme-aws", Which::Charged(december)).await
}

#[tokio::test]
async fn a_months_invoices_come_by_two_signed_requests_and_a_bare_link() {
    let v = aws(|asked| match asked.get("NextToken") {
        None => json!({"InvoiceSummaries": [
            invoice("1107", "INVOICE", "41.07"),
            invoice("r-1", "PAYMENT_RECEIPT", "41.07"),
        ], "NextToken": "more \"please\""}),
        Some(next) => {
            assert_eq!(next, "more \"please\"");
            json!({"InvoiceSummaries": [
                invoice("1107", "INVOICE", "41.07"),
                invoice("c-2", "CREDIT_MEMO", "3.00"),
            ]})
        }
    })
    .await;
    let got = fetched(v.port, |_| {}).await.unwrap();
    let rows: Vec<_> = got
        .iter()
        .map(|i| (i.id.as_str(), i.period, i.amount_cents))
        .collect();
    assert_eq!(
        rows,
        [("1107", november(), Some(4107)), ("c-2", november(), None)]
    );
    assert_eq!(got[0].file, b"%PDF-1.7 a file");
    assert_eq!(
        v.lines(),
        [
            "POST /",
            "POST /",
            "POST /",
            "GET /a%2Fb.pdf?X-Sig=a%2Bb&e=60",
            "POST /",
            "GET /a%2Fb.pdf?X-Sig=a%2Bb&e=60",
        ]
    );
    let first = v.nth(0);
    let asked: Value = serde_json::from_str(first.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(
        asked,
        json!({
            "Selector": {"ResourceType": "ACCOUNT_ID", "Value": "123456789012"},
            "Filter": {"BillingPeriod": {"Month": 11, "Year": 2026}},
            "MaxResults": 100,
        })
    );
    for n in 0..6 {
        let sent = v.nth(n);
        assert!(!sent.contains("canary"), "{sent}");
        // Nothing of the key's goes to the file store.
        let signed = sent.contains("authorization: ") || sent.contains("AKIA");
        assert_eq!(signed, sent.starts_with("POST"), "{sent}");
    }
}

#[tokio::test]
async fn a_month_with_no_invoice_is_none_and_what_cannot_be_read_is_not() {
    let v = aws(|_| json!({"InvoiceSummaries": []})).await;
    assert_eq!(fetched(v.port, |_| {}).await, Ok(vec![]));

    let mut other_month = invoice("1", "INVOICE", "1");
    other_month["BillingPeriod"]["Month"] = json!(10);
    let mut no_month = invoice("1", "INVOICE", "1");
    no_month.as_object_mut().unwrap().remove("BillingPeriod");
    for odd in [
        json!({}),
        json!({"InvoiceSummaries": [other_month]}),
        json!({"InvoiceSummaries": [no_month]}),
        json!({"InvoiceSummaries": [invoice("1", "SOMETHING_NEW", "1")]}),
        json!({"InvoiceSummaries": [invoice("../x", "INVOICE", "1")]}),
    ] {
        let answer = odd.clone();
        let v = aws(move |_| answer.clone()).await;
        let got = fetched(v.port, |_| {}).await;
        assert!(
            matches!(got, Err(NotFetched::ListUnreadable(_))),
            "{odd}: {got:?}"
        );
        assert_eq!(v.lines(), ["POST /"]);
    }
    let v = aws(|_| json!({"InvoiceSummaries": [], "NextToken": "again"})).await;
    assert_eq!(
        fetched(v.port, |_| {}).await,
        Err(NotFetched::ListNotReadWhole { pages: MAX_PAGES })
    );
}

#[tokio::test]
async fn a_refusal_is_said_from_a_closed_list_and_a_wrong_key_is_one() {
    // Another key id than the one the vendor knows signs otherwise.
    let v = aws(|_| json!({"InvoiceSummaries": []})).await;
    let got = fetched(v.port, |d| {
        d["aws"]["access_key_id"] = "AKIAEXAMPLE7654321".into()
    })
    .await;
    assert!(
        matches!(&got, Err(NotFetched::AwsRefused(why)) if why.contains("the secret")),
        "{got:?}"
    );
    for (body, known) in [
        (
            r#"{"__type":"x#AccessDeniedException","message":"SECRET WORDS"}"#,
            true,
        ),
        (r#"{"__type":"x#Whatever","message":"SECRET WORDS"}"#, false),
        ("SECRET WORDS", false),
    ] {
        let v = vendor(move |_, _| (400, body.into())).await;
        let why = fetched(v.port, |_| {}).await.unwrap_err();
        assert_eq!(matches!(why, NotFetched::AwsRefused(_)), known, "{why}");
        assert!(!why.crossing().contains("SECRET"), "{why}");
    }
    // A redirect is not followed: the request is signed for one host.
    let v = vendor(|_, _| (307, "http://evil.example.net/".into())).await;
    assert_eq!(
        fetched(v.port, |_| {}).await,
        Err(NotFetched::ListStatus(307))
    );
    assert_eq!(v.lines(), ["POST /"]);
}

/// A link to a host the definition does not list is not followed.
#[tokio::test]
async fn a_file_on_another_host_is_not_fetched() {
    let v = aws(|_| json!({"InvoiceSummaries": [invoice("1107", "INVOICE", "1")]})).await;
    let got = fetched(v.port, |d| d["hops"] = json!(["*.elsewhere.example.com"])).await;
    assert!(matches!(got, Err(NotFetched::NotSent(_))), "{got:?}");
    assert_eq!(v.lines(), ["POST /", "POST /"]);
}

/// The other ways a key is used do not take a signing key, and the owner
/// is shown what it signs.
#[tokio::test]
async fn a_signing_key_only_signs_and_the_owner_reads_what() {
    let v = aws(|_| json!({})).await;
    let tmp = tempfile::tempdir().unwrap();
    let (s, definition) = service(tmp.path(), &written(SIGNS, v.port, |_| {}));
    add(&s, &definition, true);
    let handle = definition.handle().unwrap();
    let limits = s.fetch_limits.list;
    let got = s.attach(&s.net, &handle, Method::Post, "/", &limits).await;
    assert!(matches!(got, Err(NotSent::Request(_))), "{got:?}");
    assert!(s
        .looked(crate::fetch::tests::OWNER, "acme-aws", "/")
        .await
        .is_err());
    assert_eq!(v.lines(), [""; 0]);
    let listed = s.with_store(|store, _, _| store.get(&handle)).unwrap();
    let shown = crate::words::describe(&listed) + &crate::words::describe_definition(&definition);
    for said in [
        "nothing: it signs a request, and is not in it",
        "\"123456789012\"",
        "\"AKIAEXAMPLE1234567\", two requests and no other: Invoicing.ListInvoiceSummaries and Invoicing.GetInvoicePDF",
        "a redirect to *.files.example.com",
        "\"ACME*AWS\"",
        "in the month after",
    ] {
        assert!(shown.contains(said), "{said}\n{shown}");
    }
}

#[test]
fn a_link_is_taken_only_for_the_invoice_asked_for() {
    let answer = |v: Value| v.to_string().into_bytes();
    let good = answer(json!({"InvoicePDF": {"InvoiceId": "1", "DocumentUrl": "https://x/"}}));
    assert_eq!(read_link("1", &good).unwrap(), "https://x/");
    assert!(read_link("2", &good).is_err());
    assert!(read_link("1", &answer(json!({"InvoicePDF": {"InvoiceId": "1"}}))).is_err());
    assert!(read_link("1", b"no").is_err());
}
