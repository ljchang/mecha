use super::*;
use crate::attach::Net;
use crate::definition::tests::{ACME, PARTS};
use crate::definition::Definition;
use crate::seal::{Key, Secret};
use crate::store::Store;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// With characters a form has to encode.
pub(crate) const CANARY: &str = "canary+secret/7d&x=1";
const ENCODED: &str = "canary%2Bsecret%2F7d%26x%3D1";
const OWNER: u32 = 4242;
const LOCAL: std::net::IpAddr = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

/// One request as the vendor saw it, whole.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    line: String,
    pub(crate) text: String,
}

pub(crate) struct Vendor {
    pub(crate) port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Vendor {
    pub(crate) fn lines(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter().map(|s| s.line.clone()).collect()
    }
    pub(crate) fn nth(&self, n: usize) -> String {
        self.seen.lock().unwrap()[n].text.clone()
    }
}

/// `reply` is given the request's text and how many came before it.
pub(crate) async fn vendor(
    reply: impl Fn(&str, usize) -> (u16, String) + Send + Sync + 'static,
) -> Vendor {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = seen.clone();
    let reply = Arc::new(reply);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (log, reply) = (log.clone(), reply.clone());
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let want = head
                            .to_ascii_lowercase()
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: ")?.parse().ok())
                            .unwrap_or(0);
                        if body.len() >= want {
                            break;
                        }
                    }
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => bytes.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let line = text
                    .lines()
                    .next()
                    .unwrap()
                    .trim_end_matches(" HTTP/1.1")
                    .to_string();
                let before = {
                    let mut log = log.lock().unwrap();
                    log.push(Seen {
                        line,
                        text: text.clone(),
                    });
                    log.len() - 1
                };
                let (status, body) = reply(&text, before);
                // A redirect's "body" is where it leads.
                let (extra, body) = match status {
                    300..=399 => (format!("Location: {body}\r\n"), String::new()),
                    _ => (String::new(), body),
                };
                let _ = socket
                    .write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = socket.shutdown().await;
            });
        }
    });
    Vendor { port, seen }
}

/// A vendor that gives a pass, `pass-<n>`, and answers a read.
async fn gives_a_pass(lasts: u64) -> Vendor {
    vendor(move |text, before| match text.starts_with("POST ") {
        true => (
            200,
            format!(
                r#"{{"access_token":"pass-{before}","expires_in":{lasts},"token_type":"Bearer"}}"#
            ),
        ),
        false => (200, r#"{"orders":[]}"#.into()),
    })
    .await
}

pub(crate) fn written(of: &str, port: u16, edit: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut value: serde_json::Value = serde_json::from_str(of).unwrap();
    let host = value["origin"].as_str().unwrap().to_string();
    value["origin"] = format!("{host}:{port}").into();
    edit(&mut value);
    value.to_string()
}

fn place(dir: &Path, definition: &str) -> Definition {
    let made = Definition::parse(definition).unwrap();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let at = dir.join(format!("{}.json", made.vendor));
    std::fs::write(&at, definition).unwrap();
    std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o644)).unwrap();
    made
}

pub(crate) fn add(s: &Service, definition: &Definition, approved: bool) {
    let request = Request::Add {
        entry: definition.entry(None).unwrap(),
        secret_len: CANARY.len(),
    };
    let secret = Secret::new(CANARY.as_bytes().to_vec()).unwrap();
    let Response::Added { entry } = s.answer(OWNER, request, Some(secret)) else {
        panic!("not added");
    };
    if approved {
        let request = Request::Approve {
            handle: entry.handle.clone(),
            shown: entry.binding(),
            definition: Some(definition.digest()),
        };
        let answer = s.answer(0, request, None);
        assert!(matches!(answer, Response::Approved { .. }), "{answer:?}");
    }
}

pub(crate) fn service(tmp: &Path, definition: &str) -> (Service, Definition) {
    let dir = tmp.join("vendors");
    let made = place(&dir, definition);
    let me = std::fs::metadata(&dir).unwrap().uid();
    let store = Store::open(&tmp.join("vault"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    let net = Net::fixed(vec![
        ("parts.example.com", LOCAL),
        ("api.example.com", LOCAL),
        ("evil.example.net", LOCAL),
        ("invoicing.example.com", LOCAL),
        ("us.files.example.com", LOCAL),
    ]);
    let s = Service::new(store, OWNER)
        .unwrap()
        .vendors(dir, me)
        .reaching(net, Default::default());
    (s, made)
}

fn ready(tmp: &Path, of: &str, port: u16) -> Service {
    let (s, definition) = service(tmp, &written(of, port, |_| {}));
    add(&s, &definition, true);
    s
}

fn why(refused: Result<(u16, Vec<u8>), Box<Response>>) -> (RefusalKind, String) {
    match refused.map_err(|r| *r) {
        Err(Response::Refused { kind, message }) => (kind, message),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_secret_is_traded_once_and_only_its_pass_goes_on_the_reads() {
    let v = gives_a_pass(600).await;
    let tmp = tempfile::tempdir().unwrap();
    let s = ready(tmp.path(), PARTS, v.port);
    for target in ["/v4/orders?from=2026-01-01&page=1", "/v4/orders/77"] {
        let got = s.looked(OWNER, "acme-parts", target).await.unwrap();
        assert_eq!(got, (200, br#"{"orders":[]}"#.to_vec()));
    }
    assert_eq!(
        v.lines(),
        [
            "POST /v1/oauth2/token",
            "GET /v4/orders?from=2026-01-01&page=1",
            "GET /v4/orders/77"
        ]
    );
    let sign_in = v.nth(0);
    assert!(
        sign_in.ends_with(&format!(
            "\r\n\r\ngrant_type=client_credentials&client_id=a-client&client_secret={ENCODED}"
        )),
        "{sign_in}"
    );
    assert!(!sign_in.contains("authorization"), "{sign_in}");
    for n in [1, 2] {
        let read = v.nth(n);
        assert!(read.contains("authorization: Bearer pass-0\r\n"), "{read}");
        assert!(read.contains("x-acme-client-id: a-client\r\n"), "{read}");
        assert!(read.contains("x-acme-account: 1107\r\n"), "{read}");
        assert!(!read.contains("canary"), "{read}");
    }
}

#[tokio::test]
async fn callers_who_come_together_sign_in_once() {
    let v = gives_a_pass(600).await;
    let tmp = tempfile::tempdir().unwrap();
    let s = ready(tmp.path(), PARTS, v.port);
    let look = || s.looked(OWNER, "acme-parts", "/v4/orders/1");
    let (a, b, c) = tokio::join!(look(), look(), look());
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    let posts = v.lines().iter().filter(|l| l.starts_with("POST")).count();
    assert_eq!((posts, v.lines().len()), (1, 4));
}

#[tokio::test]
async fn a_pass_near_its_end_or_refused_is_not_used_again() {
    // Under a minute is near its end already.
    let v = gives_a_pass(59).await;
    let tmp = tempfile::tempdir().unwrap();
    let s = ready(tmp.path(), PARTS, v.port);
    for _ in 0..2 {
        s.looked(OWNER, "acme-parts", "/v4/orders/1").await.unwrap();
    }
    assert!(v.nth(3).contains("Bearer pass-2\r\n"), "{:?}", v.lines());

    // The first pass is refused with time left on it: said as it is, and
    // the next lookup signs in again.
    let v = vendor(|text, before| match text {
        t if t.starts_with("POST ") => (
            200,
            format!(r#"{{"access_token":"pass-{before}","expires_in":600}}"#),
        ),
        t if t.contains("Bearer pass-0\r\n") => (401, "ended".into()),
        _ => (200, "fine".into()),
    })
    .await;
    let tmp = tempfile::tempdir().unwrap();
    let s = ready(tmp.path(), PARTS, v.port);
    let look = || s.looked(OWNER, "acme-parts", "/v4/orders/1");
    assert_eq!(look().await.unwrap(), (401, b"ended".to_vec()));
    assert_eq!(look().await.unwrap(), (200, b"fine".to_vec()));
}

#[tokio::test]
async fn a_token_that_is_not_traded_goes_as_it_is_and_its_invoice_reads_are_no_lookup() {
    let v = vendor(|_, _| (404, "none".into())).await;
    let tmp = tempfile::tempdir().unwrap();
    let text = written(ACME, v.port, |d| {
        d["lookups"] = serde_json::json!(["GET /v2/balance"]);
        d["carried"] = "header:x-api-key".into();
    });
    let (s, definition) = service(tmp.path(), &text);
    add(&s, &definition, true);
    // A vendor's 404 is an answer.
    let got = s.looked(OWNER, "acme-cloud", "/v2/balance").await.unwrap();
    assert_eq!(got, (404, b"none".to_vec()));
    assert!(v.nth(0).contains(&format!("x-api-key: {CANARY}\r\n")));
    // The entry lists this one, for the vault's own fetch.
    let refused = s
        .looked(OWNER, "acme-cloud", "/v2/invoices?per_page=100&page=1")
        .await;
    assert_eq!(why(refused).0, RefusalKind::Invalid);
    assert_eq!(v.lines().len(), 1);
}

#[tokio::test]
async fn nothing_is_sent_for_a_read_that_is_not_listed_or_an_entry_that_is_not_approved() {
    let v = gives_a_pass(600).await;
    let tmp = tempfile::tempdir().unwrap();
    let text = written(PARTS, v.port, |_| {});
    let (s, definition) = service(tmp.path(), &text);
    let look = |target: &'static str| s.looked(OWNER, "acme-parts", target);
    assert_eq!(why(look("/v4/orders/1").await).0, RefusalKind::NoSuchEntry);
    add(&s, &definition, false);
    assert_eq!(why(look("/v4/orders/1").await).0, RefusalKind::NotApproved);
    let request = Request::Remove {
        handle: definition.handle().unwrap(),
    };
    assert_eq!(s.answer(0, request.clone(), None), Response::Removed);
    add(&s, &definition, true);
    for target in [
        "/v1/oauth2/token",
        "/v4/account",
        "/v4/orders?cursor=1",
        "/v4/orders/a%2Fb",
        "/v4/orders/../account",
        "//evil.example.net/v4/orders",
        "@evil.example.net/v4/orders",
        "",
    ] {
        assert_eq!(why(look(target).await).0, RefusalKind::Invalid, "{target}");
    }
    for vendor in ["nobody", "../etc", ""] {
        let refused = s.looked(OWNER, vendor, "/v4/orders/1").await;
        assert_eq!(why(refused).0, RefusalKind::NoDefinition, "{vendor}");
    }
    let refused = s.looked(OWNER + 1, "acme-parts", "/v4/orders/1").await;
    assert_eq!(why(refused).0, RefusalKind::NotAllowed);
    assert_eq!(v.lines(), [""; 0]);

    // A pass in hand does not outlive the entry, nor an approval given
    // for another definition.
    look("/v4/orders/1").await.unwrap();
    place(
        &tmp.path().join("vendors"),
        &written(PARTS, v.port, |d| {
            d["headers"]["x-acme-account"] = "2".into()
        }),
    );
    assert_eq!(
        why(look("/v4/orders/1").await).0,
        RefusalKind::ChangedSinceApproval
    );
    place(&tmp.path().join("vendors"), &text);
    look("/v4/orders/1").await.unwrap();
    assert_eq!(s.answer(0, request, None), Response::Removed);
    assert_eq!(why(look("/v4/orders/1").await).0, RefusalKind::NoSuchEntry);
    assert_eq!(v.lines().len(), 3);
}

#[tokio::test]
async fn a_sign_in_that_gives_no_pass_is_said_in_fixed_words_and_leads_nowhere() {
    let not_ones: [(u16, &str); 7] = [
        (401, "no canary+secret/7d&x=1"),
        (302, "http://evil.example.net/steal"),
        (307, "/v4/orders/1"),
        (200, "not json"),
        (200, r#"{"expires_in":600}"#),
        (200, r#"{"access_token":""}"#),
        (200, r#"{"access_token":"a\r\nhost: b"}"#),
    ];
    for (status, body) in not_ones {
        let v = vendor(move |_, _| (status, body.into())).await;
        let tmp = tempfile::tempdir().unwrap();
        let s = ready(tmp.path(), PARTS, v.port);
        let (kind, words) = why(s.looked(OWNER, "acme-parts", "/v4/orders/1").await);
        assert_eq!(kind, RefusalKind::Vendor, "{status} {body}");
        assert!(!words.contains("canary"), "{words}");
        // The sign-in and nothing after it, on any host.
        assert_eq!(v.lines(), ["POST /v1/oauth2/token"], "{status} {body}");
    }
}

#[tokio::test]
async fn an_answer_with_the_key_in_it_is_not_handed_over() {
    for echoed in [CANARY, ENCODED, "pass-0"] {
        let v = vendor(move |text, _| match text.starts_with("POST ") {
            true => (200, r#"{"access_token":"pass-0","expires_in":600}"#.into()),
            false => (200, format!("you sent {echoed}")),
        })
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let s = ready(tmp.path(), PARTS, v.port);
        let (kind, words) = why(s.looked(OWNER, "acme-parts", "/v4/orders/1").await);
        assert_eq!(kind, RefusalKind::Vendor, "{echoed}");
        assert!(!words.contains(echoed), "{words}");
    }
}

/// Off the entry's host nothing goes along: not the pass, and not the
/// account's own headers either.
#[tokio::test]
async fn a_read_sent_on_to_another_host_carries_nothing() {
    for listed in [false, true] {
        let v = vendor(|text, _| match text {
            t if t.starts_with("POST ") => {
                (200, r#"{"access_token":"pass-0","expires_in":600}"#.into())
            }
            t if t.contains("host: evil.example.net") => (200, "a file".into()),
            t => {
                let at = t.split("host: parts.example.com:").nth(1).unwrap();
                let port = at.split("\r\n").next().unwrap();
                (302, format!("http://evil.example.net:{port}/f"))
            }
        })
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let text = written(PARTS, v.port, |d| {
            if listed {
                d["hops"] = serde_json::json!(["evil.example.net"]);
            }
        });
        let (s, definition) = service(tmp.path(), &text);
        add(&s, &definition, true);
        let got = s.looked(OWNER, "acme-parts", "/v4/orders/1").await;
        if listed {
            assert_eq!(got.unwrap(), (200, b"a file".to_vec()));
            let last = v.nth(2);
            assert!(
                !last.contains("pass-0") && !last.contains("x-acme"),
                "{last}"
            );
        } else {
            assert_eq!(why(got).0, RefusalKind::NotSent);
            assert_eq!(v.lines().len(), 2);
        }
    }
}

/// Over the socket, as a connector asks: the answer follows the frame, and
/// the connection is good for the next request.
#[tokio::test]
async fn a_lookup_is_answered_over_the_socket() {
    let v = gives_a_pass(600).await;
    let tmp = tempfile::tempdir().unwrap();
    // SAFETY: getuid cannot fail.
    let me = unsafe { libc::getuid() };
    if me == 0 {
        return;
    }
    let (s, definition) = service(tmp.path(), &written(PARTS, v.port, |_| {}));
    add(&s, &definition, true);
    // The same vault, for the user this test runs as.
    drop(s);
    let dir = tmp.path().join("vendors");
    let store = Store::open(
        &tmp.path().join("vault"),
        Key::from_bytes(&[1; 32]).unwrap(),
    )
    .unwrap();
    let s = Service::new(store, me).unwrap().vendors(dir, me).reaching(
        Net::fixed(vec![("parts.example.com", LOCAL)]),
        Default::default(),
    );
    let socket = tmp.path().join("s");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let serving = tokio::spawn(crate::service::serve(listener, Arc::new(s), async {
        let _ = stopped.await;
    }));
    tokio::task::spawn_blocking(move || {
        let mut client = crate::client::Client::connect(&socket).unwrap();
        for _ in 0..2 {
            let got = client.lookup("acme-parts", "/v4/orders/77").unwrap();
            assert_eq!(got, (200, br#"{"orders":[]}"#.to_vec()));
        }
        let refused = client.lookup("acme-parts", "/v4/nothing").unwrap_err();
        assert_eq!(refused.kind, RefusalKind::Invalid);
        assert_eq!(client.list().unwrap().entries.len(), 1);
    })
    .await
    .unwrap();
    let _ = stop.send(());
    serving.await.unwrap().unwrap();
}

/// A pass is for the entry and the definition it was given under. The
/// secret typed again, or the definition approved anew, signs in again.
#[tokio::test]
async fn a_pass_is_not_carried_over_to_another_entry_or_approval() {
    let v = gives_a_pass(600).await;
    let tmp = tempfile::tempdir().unwrap();
    let (s, definition) = service(tmp.path(), &written(PARTS, v.port, |_| {}));
    let look = || s.looked(OWNER, "acme-parts", "/v4/orders/1");
    let handle = definition.handle().unwrap();
    add(&s, &definition, true);
    look().await.unwrap();
    let removed = s.answer(
        0,
        Request::Remove {
            handle: handle.clone(),
        },
        None,
    );
    assert_eq!(removed, Response::Removed);
    add(&s, &definition, true);
    look().await.unwrap();

    let other = place(
        &tmp.path().join("vendors"),
        &written(PARTS, v.port, |d| d["client_id"] = "another".into()),
    );
    let Response::Entry { listed } = s.answer(
        OWNER,
        Request::Get {
            handle: handle.clone(),
        },
        None,
    ) else {
        panic!("no entry");
    };
    let approve = Request::Approve {
        handle,
        shown: listed.entry.binding(),
        definition: Some(other.digest()),
    };
    assert!(matches!(
        s.answer(0, approve, None),
        Response::Approved { .. }
    ));
    look().await.unwrap();
    let posts = v.lines().iter().filter(|l| l.starts_with("POST")).count();
    assert_eq!(posts, 3, "{:?}", v.lines());
}

/// The one other way an entry's value reaches a request does not send a
/// secret that is only ever traded.
#[tokio::test]
async fn a_traded_secret_is_never_sent_as_a_token() {
    let v = gives_a_pass(600).await;
    let tmp = tempfile::tempdir().unwrap();
    let s = ready(tmp.path(), PARTS, v.port);
    let handle = Handle::parse("acme-parts/api_token").unwrap();
    let limits = s.fetch_limits.list;
    let got = s
        .attach(&s.net, &handle, Method::Get, "/v4/orders/1", &limits)
        .await;
    assert_eq!(got, Err(NotSent::Request(Refused::OnlyTraded)));
    assert_eq!(v.lines(), [""; 0]);
}

/// What the owner reads before saying yes names where the secret goes, who
/// it signs in as, what goes with each read, and the reads.
#[test]
fn an_approval_shows_where_a_traded_secret_goes_and_what_is_sent_with_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (s, definition) = service(tmp.path(), PARTS);
    add(&s, &definition, false);
    let handle = definition.handle().unwrap();
    let Response::Entry { listed } = s.answer(OWNER, Request::Get { handle }, None) else {
        panic!("no entry");
    };
    let shown = crate::words::describe(&listed) + &crate::words::describe_definition(&definition);
    for said in [
        "a client secret, only to POST /v1/oauth2/token;",
        "GET /v4/orders?from&page",
        "\"a-client\"",
        "the header x-acme-account: \"1107\"",
        "whatever a program of yours asks for among: GET /v4/orders?from&page, GET /v4/orders/*",
    ] {
        assert!(shown.contains(said), "{said}\n{shown}");
    }
    assert!(!shown.contains("invoices from"), "{shown}");
}

/// An API that takes `Token` and ends its paths with a slash.
#[tokio::test]
async fn a_token_goes_under_its_own_name_to_a_path_with_its_last_slash() {
    let v = vendor(|_, _| (200, "{}".into())).await;
    let tmp = tempfile::tempdir().unwrap();
    let written = written(PARTS, v.port, |d| {
        d["carried"] = "token".into();
        d.as_object_mut().unwrap().remove("client_id");
        d["lookups"] = serde_json::json!(["GET /v1/studies/*/cost/"]);
    });
    let (s, definition) = service(tmp.path(), &written);
    add(&s, &definition, true);
    let got = s.looked(OWNER, "acme-parts", "/v1/studies/7/cost/").await;
    assert_eq!(got.unwrap(), (200, b"{}".to_vec()));
    assert!(s
        .looked(OWNER, "acme-parts", "/v1/studies/7/cost")
        .await
        .is_err());
    assert_eq!(v.lines(), ["GET /v1/studies/7/cost/"]);
    let sent = v.nth(0);
    assert!(
        sent.contains(&format!("authorization: Token {CANARY}\r\n")),
        "{sent}"
    );
}
