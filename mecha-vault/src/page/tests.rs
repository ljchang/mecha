//! The page over its own port, driven as a browser would, with a device
//! that signs as a passkey does.

use super::*;
use crate::entry::{Kind, NewEntry, Origin};
use crate::passkey::tests::Device;
use crate::proto;
use crate::seal::{Key, Secret};
use crate::store::Standing;
use base64::engine::general_purpose::STANDARD;
use std::path::Path;

const CANARY: &str = "canary-7d21c0de55aa";
const OWNER: u32 = 4242;
const AT: &str = "https://host.example.ts.net:8445";

struct Site {
    door: Arc<Door>,
    service: Arc<Service>,
    url: String,
    http: reqwest::Client,
}

fn password(account: &str) -> NewEntry {
    NewEntry {
        handle: Handle::new("acme", Kind::Password).unwrap(),
        username: Some(account.into()),
        origins: vec![Origin::parse("https://acme.example").unwrap()],
        uses: vec![],
        hops: vec![],
        carried: None,
    }
}

async fn site_with(dir: &Path, change: impl FnOnce(&mut Door)) -> Site {
    let store = Store::open(&dir.join("vault"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    let mut door = Door::at(AT).unwrap();
    door.port = 0;
    change(&mut door);
    let door = Arc::new(door);
    let service = Arc::new(Service::new(store, OWNER).unwrap().door(door.clone()));
    let listener = door.listen().await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve(listener, door.clone(), service.clone()));
    Site {
        door,
        service,
        url,
        http: reqwest::Client::new(),
    }
}

async fn site(dir: &Path) -> Site {
    site_with(dir, |_| {}).await
}

impl Site {
    fn add(&self, account: &str) {
        let secret = Secret::new(CANARY.as_bytes().to_vec()).unwrap();
        self.service
            .with_store(|s, _, now| s.add(password(account), secret, now))
            .unwrap();
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.http
            .post(format!("{}{path}", self.url))
            .header("host", "host.example.ts.net:8445")
            .header("origin", AT)
            .header("content-type", "application/json")
    }

    async fn ask(&self, path: &str, token: &str, body: &Value) -> (u16, Value) {
        let mut request = self.post(path).body(body.to_string());
        if !token.is_empty() {
            request = request.header(TOKEN, token);
        }
        let answer = request.send().await.unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap())
    }

    async fn ask_setup(&self, token: &str, all: &Value, value: &str) -> (u16, Value) {
        let answer = self
            .http
            .post(format!("{}/api/setup", self.url))
            .header("host", "host.example.ts.net:8445")
            .header("origin", AT)
            .header("content-type", "application/octet-stream")
            .header(TOKEN, token)
            .header(ENTRY, URL_SAFE_NO_PAD.encode(all.to_string()))
            .body(value.to_string())
            .send()
            .await
            .unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap())
    }

    /// A site and its password, set up with one signature.
    async fn set_up(&self, device: &Device, token: &str, all: &Value, value: &str) -> (u16, Value) {
        let (status, said) = self.ask_setup(token, all, value).await;
        if status != 200 {
            return (status, said);
        }
        let body = self.signed(device, &said);
        self.ask("/api/finish", token, &body).await
    }

    async fn typed(&self, view: &str, text: &str) -> (u16, Value) {
        let answer = self
            .http
            .post(format!("{}/api/view/type", self.url))
            .header("host", "host.example.ts.net:8445")
            .header("origin", AT)
            .header("content-type", "application/octet-stream")
            .header(TOKEN, view)
            .body(text.to_string())
            .send()
            .await
            .unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap())
    }

    /// The challenge a begun act gave, as the vault holds it.
    fn challenge(&self, said: &Value) -> Challenge {
        let text = said["challenge"].as_str().unwrap();
        let held = self.door.held();
        held.asked
            .iter()
            .find(|a| a.challenge.text() == text)
            .unwrap()
            .challenge
    }

    async fn enrol(&self, device: &Device) -> (u16, Value) {
        let code = self.door.invite().unwrap();
        let body = json!({ "code": code, "name": "phone" });
        let (status, said) = self.ask("/api/enrol/begin", "", &body).await;
        assert_eq!(status, 200, "{said}");
        self.enrol_with(device, &said).await
    }

    async fn enrol_with(&self, device: &Device, said: &Value) -> (u16, Value) {
        let made = device.enrol(&self.challenge(said));
        let body = json!({ "challenge": said["challenge"], "enrolment": {
            "client_data": made.client_data, "authenticator_data": made.authenticator_data } });
        self.ask("/api/enrol/finish", "", &body).await
    }

    fn signed(&self, device: &Device, said: &Value) -> Value {
        let signed = device.sign(&self.challenge(said));
        json!({ "challenge": said["challenge"], "signed": {
            "id": signed.id, "client_data": signed.client_data,
            "authenticator_data": signed.authenticator_data, "signature": signed.signature } })
    }

    async fn act(&self, device: &Device, token: &str, act: Value) -> (u16, Value) {
        let (status, said) = self.ask("/api/begin", token, &act).await;
        if status != 200 {
            return (status, said);
        }
        let body = self.signed(device, &said);
        self.ask("/api/finish", token, &body).await
    }

    async fn open(&self, device: &Device) -> String {
        let (status, said) = self.act(device, "", json!({ "act": "open" })).await;
        assert_eq!(status, 200, "{said}");
        said["token"].as_str().unwrap().into()
    }

    async fn listing(&self, token: &str) -> Value {
        let (status, said) = self.ask("/api/listing", token, &json!({})).await;
        assert_eq!(status, 200, "{said}");
        said
    }

    fn standing(&self) -> Standing {
        let handle = Handle::new("acme", Kind::Password).unwrap();
        self.service
            .with_store(|s, _, _| s.get(&handle))
            .unwrap()
            .standing
    }
}

fn device(id: &[u8]) -> Device {
    Device::new(&Page::parse(AT).unwrap(), id)
}

#[tokio::test]
async fn an_enrolled_device_opens_approves_and_removes() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    site.add("me@example.org");
    let phone = device(b"phone");
    assert_eq!(site.enrol(&phone).await.0, 200);
    let token = site.open(&phone).await;
    let said = site.listing(&token).await;
    let entry = &said["entries"][0];
    let says = entry["says"].as_str().unwrap();
    assert!(says.contains("me@example.org") && says.contains("https://acme.example"));
    assert!(!said.to_string().contains(CANARY));
    assert_eq!(entry["approved"], false);
    assert_eq!(said["passkeys"][0]["name"], "phone");

    let approve = json!({ "act": "approve", "handle": entry["handle"],
        "shown": entry["shown"], "definition": entry["definition"] });
    let (status, said) = site.act(&phone, &token, approve).await;
    assert_eq!(status, 200, "{said}");
    assert!(matches!(site.standing(), Standing::Approved { .. }));
    let entry = &site.listing(&token).await["entries"][0];
    assert_eq!(entry["approved"], true);

    let remove = json!({ "act": "remove", "handle": entry["handle"], "shown": entry["shown"] });
    assert_eq!(site.act(&phone, &token, remove).await.0, 200);
    assert_eq!(site.listing(&token).await["entries"], json!([]));
}

/// `acme` and its password, with what each replaces.
fn acme_with(login: &str, was: (Value, Value)) -> Value {
    let mut entry = json!(password(login));
    entry["origins"] = json!(["https://login.acme.example"]);
    json!({ "site": crate::enrolled::tests::acme(), "was_site": was.0,
        "entry": entry, "was_entry": was.1 })
}

#[test]
fn passwordless_setup_removes_only_the_password_shown() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(
        &tmp.path().join("vault"),
        Key::from_bytes(&[1; 32]).unwrap(),
    )
    .unwrap();
    let definitions = Definitions::default();
    let mut all = acme_with("owner@acme.example", (Value::Null, Value::Null));
    let setup = |all: &Value| serde_json::from_value::<Setup>(all.clone()).unwrap();
    let password = Secret::new(CANARY.as_bytes().to_vec()).unwrap();
    set_up(setup(&all), Some(password), &store, &definitions, 1).unwrap();
    all["was_site"] = json!(store.sites().unwrap()[0].digest());
    all["entry"] = Value::Null;
    assert!(setup(&all).check(&definitions, false).is_err());
    all["site"]["login"] = json!("owner@acme.example");
    all["site"]["emailed"] =
        json!({"from":"send@acme.example","wants":{"kind":"code","length":6,"digits":true}});
    assert!(setup(&all).check(&definitions, true).is_err());
    assert!(set_up(setup(&all), None, &store, &definitions, 2).is_err());
    all["was_entry"] = json!(store.list().unwrap().entries[0].entry.binding());
    let says = setup(&all).says();
    for word in [
        "removed",
        "owner@acme.example",
        "send@acme.example",
        "6 digits",
    ] {
        assert!(says.contains(word));
    }
    set_up(setup(&all), None, &store, &definitions, 2).unwrap();
    let listed = listing(&store, &definitions).unwrap();
    assert_eq!(listed["sites"][0]["site"], all["site"]);
    assert_eq!(listed["entries"], json!([]));
}

/// One signature sets up the site and approves its password. Before it
/// nothing is kept, and the value is in nothing the page is told.
#[tokio::test]
async fn a_site_and_its_password_are_one_thing_to_sign() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let none = || (Value::Null, Value::Null);
    let all = acme_with("me@example.org", none());
    assert_eq!(site.ask_setup("", &all, CANARY).await.0, 401);
    let (status, asked) = site.ask_setup(&token, &all, CANARY).await;
    assert_eq!(status, 200, "{asked}");
    let says = asked["says"].as_str().unwrap();
    for shown in [
        "login.acme.example",
        "*.cdn.example",
        "/billing",
        "me@example.org",
        "types it at",
    ] {
        assert!(says.contains(shown), "{shown}: {says}");
    }
    // The login is read before it is signed, also when the site shows
    // another name.
    let mut other = all.clone();
    other["entry"]["username"] = json!("typed@example.org");
    let (_, said) = site.ask_setup(&token, &other, CANARY).await;
    let says = said["says"].as_str().unwrap();
    assert!(says.contains("typed@example.org") && says.contains("me@example.org"));
    let nothing = |said: &Value| said["sites"] == json!([]) && said["entries"] == json!([]);
    let forged = site.signed(&device(b"stranger"), &asked);
    assert_eq!(site.ask("/api/finish", &token, &forged).await.0, 403);
    assert!(
        nothing(&site.listing(&token).await),
        "kept without a signature"
    );

    let (status, said) = site.set_up(&phone, &token, &all, CANARY).await;
    assert_eq!(status, 200, "{said}");
    assert!(matches!(site.standing(), Standing::Approved { .. }));
    let listed = site.listing(&token).await;
    assert_eq!(listed["sites"][0]["site"], all["site"]);
    let value = || {
        let handle = Handle::new("acme", Kind::Password).unwrap();
        site.service.with_store(|s, _, now| {
            let took = s.take(&handle, &crate::service::listed_only(), now);
            took.unwrap().1.expose().to_vec()
        })
    };
    assert_eq!(value(), CANARY.as_bytes());

    // Again as if there were none: an owner who was not shown what is
    // there does not replace it, by either half.
    let shown = |of: &str| listed[of][0]["shown"].clone();
    for was in [
        none(),
        (shown("sites"), Value::Null),
        (Value::Null, shown("entries")),
    ] {
        let again = acme_with("other@example.org", was);
        assert_eq!(site.set_up(&phone, &token, &again, "x").await.0, 409);
    }
    assert_eq!(value(), CANARY.as_bytes());

    // Changed with no password typed: the same value, for the new entry,
    // approved. One set up before for another address is mended this way.
    let mut moved = acme_with("me@example.org", (shown("sites"), shown("entries")));
    moved["entry"]["origins"] = json!(["https://app.acme.example"]);
    let (status, said) = site.set_up(&phone, &token, &moved, "").await;
    assert_eq!(status, 200, "{said}");
    assert!(matches!(site.standing(), Standing::Approved { .. }));
    assert_eq!(value(), CANARY.as_bytes());
    let now = site.listing(&token).await;
    let says = now["entries"][0]["says"].as_str().unwrap();
    assert!(
        says.contains("app.acme.example") && !says.contains("login."),
        "{says}"
    );

    for said in [asked, said, now.clone()] {
        assert!(!said.to_string().contains(CANARY), "{said}");
    }
    for file in std::fs::read_dir(tmp.path().join("vault")).unwrap() {
        let text = std::fs::read(file.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&text).contains(CANARY));
    }

    // Dropped as it was shown, its password with it.
    let drop = |site: &Value, password: &Value| json!({ "act": "drop_site", "name": "acme", "shown": site, "password": password });
    let (a_site, a_password) = (&now["sites"][0]["shown"], &now["entries"][0]["shown"]);
    for stale in [
        drop(&listed["sites"][0]["shown"], &listed["entries"][0]["shown"]),
        drop(a_site, &Value::Null),
    ] {
        assert_eq!(site.act(&phone, &token, stale).await.0, 409);
    }
    let (status, _) = site.act(&phone, &token, drop(a_site, a_password)).await;
    assert_eq!(status, 200);
    assert!(nothing(&site.listing(&token).await));
}

/// With no room for the site, its password is not kept without it.
#[tokio::test]
async fn a_full_list_of_sites_keeps_no_password_either() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    site.service.with_store(|s, _, _| {
        for i in 0..crate::store::MAX_SITES {
            let mut one = crate::enrolled::tests::acme();
            one.name = format!("site-{i}");
            s.enrol_site(one, None).unwrap();
        }
    });
    let all = acme_with("me@example.org", (Value::Null, Value::Null));
    assert_eq!(site.set_up(&phone, &token, &all, CANARY).await.0, 409);
    assert_eq!(site.listing(&token).await["entries"], json!([]));
}

/// What is wrong with it is said before the passkey is asked for.
#[tokio::test]
async fn a_set_up_that_does_not_fit_together_is_refused_unsigned() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let good = acme_with("me@example.org", (Value::Null, Value::Null));
    let with = |at: &str, value: Value| {
        let mut all = good.clone();
        *all.pointer_mut(at).unwrap() = value;
        all
    };
    for (all, says) in [
        (
            with("/entry/handle", json!("other/password")),
            "not this site's",
        ),
        (with("/entry/handle", json!("acme/api_token")), ""),
        (with("/entry/origins", json!([])), ""),
        (
            with("/entry/origins", json!(["http://login.acme.example"])),
            "",
        ),
        (
            with("/entry/origins", json!(["https://elsewhere.example"])),
            "not one of the site's own",
        ),
        (
            with("/site/start", json!("https://elsewhere.example")),
            "not one of its hosts",
        ),
    ] {
        let (status, said) = site.ask_setup(&token, &all, CANARY).await;
        assert_eq!(status, 400, "{said}");
        assert!(said["error"].as_str().unwrap().contains(says), "{said}");
        assert!(!said.to_string().contains(CANARY));
    }
    let (status, said) = site.ask_setup(&token, &good, "").await;
    assert_eq!((status, &said["error"]), (400, &json!("type the password")));
    assert!(
        site.door.held().asked.is_empty(),
        "a refused password waits"
    );
}

/// The password of a question nobody answered does not wait for the next
/// request to be dropped.
#[tokio::test]
async fn an_unanswered_set_up_is_dropped_with_its_password() {
    use std::sync::atomic::AtomicU64;
    use std::sync::LazyLock;
    static AHEAD: AtomicU64 = AtomicU64::new(0);
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    let tmp = tempfile::tempdir().unwrap();
    let site = site_with(tmp.path(), |door| {
        door.now = || *START + Duration::from_secs(AHEAD.load(Ordering::SeqCst));
    })
    .await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let all = acme_with("me@example.org", (Value::Null, Value::Null));
    assert_eq!(site.ask_setup(&token, &all, CANARY).await.0, 200);
    tokio::time::pause();
    tokio::time::sleep(SWEPT * 2).await;
    assert_eq!(site.door.held().asked.len(), 1, "dropped before its time");
    AHEAD.store(ASKED.as_secs() + 1, Ordering::SeqCst);
    tokio::time::sleep(SWEPT * 2).await;
    assert!(site.door.held().asked.is_empty());
}

/// The look goes to the address typed, in a private window, and proposes
/// what the site's own pages say.
#[tokio::test]
async fn a_site_is_looked_at_by_a_browser_that_holds_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let script = crate::site::view::tests::Script::default();
    *script.page.lock().unwrap() = Some(json!({
        "origin": "https://acme.example", "fields": [{ "kind": "password" }], "presses": [],
    }));
    let visits: Arc<Mutex<Vec<String>>> = Arc::default();
    let opener: live::Opener = {
        let (script, visits) = (script.clone(), visits.clone());
        Arc::new(move |visit| {
            let public = matches!(visit.reach, crate::site::view::Reach::Public(_));
            visits
                .lock()
                .unwrap()
                .push(format!("{} {public}", visit.id));
            let script = script.clone();
            Box::pin(async move { script.view(visit.place).await })
        })
    };
    let site = site_with(tmp.path(), |d| d.opener = Some(opener)).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let ask = |address: &str| json!({ "address": address });
    let good = ask("https://acme.example/account?ticket=secret");
    assert_eq!(site.ask("/api/find", "", &good).await.0, 401);
    for bad in [
        "http://acme.example",
        "https://127.0.0.1/",
        "https://acme.example:8443/",
        "acme",
    ] {
        assert_eq!(
            site.ask("/api/find", &token, &ask(bad)).await.0,
            400,
            "{bad}"
        );
    }
    assert!(visits.lock().unwrap().is_empty());
    let (status, found) = site.ask("/api/find", &token, &good).await;
    assert_eq!(status, 200, "{found}");
    assert_eq!(found["signs_in_at"], "https://acme.example");
    assert_eq!(found["name"], "acme");
    assert_eq!(*visits.lock().unwrap(), ["looking- true"]);
    assert!(Handle::new("looking-", Kind::Password).is_err(), "a site's");
    assert!(script.closed.load(Ordering::SeqCst));
    assert_eq!(
        script.was_asked("Target.createTarget")[0]["browserContextId"],
        "W"
    );
    assert_eq!(
        script.was_asked("Browser.setDownloadBehavior")[0]["browserContextId"],
        "W"
    );
    let went = script.was_asked("Page.navigate");
    assert_eq!(went[0]["url"], "https://acme.example/account");
}

/// The first build with a page wrote `keys` and this mark. A phone set up
/// then still opens the vault.
#[test]
fn passkeys_kept_by_the_first_build_are_still_read() {
    let tmp = tempfile::tempdir().unwrap();
    let key = || Key::from_bytes(&[1; 32]).unwrap();
    let store = Store::open(&tmp.path().join("v"), key()).unwrap();
    let page = crate::passkey::Page::parse(AT).unwrap();
    let challenge = crate::passkey::Challenge::of(&[7; 32], &Digest::of(b"enrol"));
    let made = device(b"phone").enrol(&challenge);
    let kept = vec![Enrolled {
        key: crate::passkey::enrolled(&made, &page, &challenge).unwrap(),
        name: "My phone".into(),
        at: 1,
    }];
    let mut record = b"mecha-vault passkeys v1\0".to_vec();
    record.extend(serde_json::to_vec(&kept).unwrap());
    let file = json!({ "version": 1, "keys": kept, "mark": key().mark(&record) });
    std::fs::write(store.dir().join("passkeys.json"), file.to_string()).unwrap();
    assert_eq!(store.passkeys().unwrap(), kept);
}

/// A site that does not fit is refused and the ones there stay readable;
/// and one list's file is not the other's.
#[test]
fn a_list_of_sites_that_is_full_is_still_read() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("v"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    let label = "a".repeat(60);
    let hosts = |n: usize| -> Vec<_> {
        (0..n)
            .map(|i| {
                let host = format!("*.h{i}.{label}.{label}.{label}.example");
                crate::entry::HostPattern::parse(&host).unwrap()
            })
            .collect()
    };
    let mut widest = crate::enrolled::tests::acme();
    widest.hosts.extend(hosts(crate::enrolled::MAX_HOSTS - 2));
    widest.assets = (0..crate::enrolled::MAX_HOSTS)
        .map(|i| {
            let host = format!("*.a{i}.{label}.{label}.{label}.example");
            crate::entry::HostPattern::parse(&host).unwrap()
        })
        .collect();
    widest.path = format!("/{}", "p".repeat(499));
    widest.account = "\u{10348}".repeat(200);
    let named = |site: &crate::enrolled::Site, i: usize| {
        let mut site = site.clone();
        site.name = format!("site-{i}");
        site
    };
    let mut kept = 0;
    while store.enrol_site(named(&widest, kept), None).is_ok() {
        kept += 1;
    }
    assert!(kept >= 5, "{kept}");
    assert_eq!(store.sites().unwrap().len(), kept);
    let usual = Store::open(&tmp.path().join("u"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    for i in 0..crate::store::MAX_SITES {
        let site = named(&crate::enrolled::tests::acme(), i);
        usual.enrol_site(site, None).unwrap();
    }
    let one_more = crate::enrolled::tests::acme();
    assert!(usual.enrol_site(one_more, None).is_err());
    assert_eq!(usual.sites().unwrap().len(), crate::store::MAX_SITES);

    // Empty lists look alike but for their names, and are not each other's.
    let other = Store::open(&tmp.path().join("w"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    let site = crate::enrolled::tests::acme();
    other.enrol_site(site.clone(), None).unwrap();
    other.drop_site("acme", &site.digest()).unwrap();
    std::fs::copy(
        other.dir().join("sites.json"),
        other.dir().join("passkeys.json"),
    )
    .unwrap();
    assert!(other.sites().unwrap().is_empty());
    assert!(other.passkeys().is_err());
}

/// Anyone may ask to open. However often they do, a prompt the owner is
/// answering for something else is still good.
#[tokio::test]
async fn a_flood_of_openings_takes_away_no_other_prompt() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let invite = json!({ "act": "invite" });
    let (_, said) = site.ask("/api/begin", &token, &invite).await;
    for _ in 0..HELD + 5 {
        let open = json!({ "act": "open" });
        assert_eq!(site.ask("/api/begin", "", &open).await.0, 200);
    }
    assert_eq!(site.door.held().asked.len(), HELD + 1);
    let body = site.signed(&phone, &said);
    assert_eq!(site.ask("/api/finish", &token, &body).await.0, 200);
}

/// The gate's line: an unsigned request opens nothing.
#[tokio::test]
async fn unsigned_nothing_of_the_vaults_is_told_or_changed() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    site.add("me@example.org");
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let shown = {
        let token = site.open(&phone).await;
        site.listing(&token).await["entries"][0]["shown"].clone()
    };
    let act = json!({ "act": "approve", "handle": "acme/password", "shown": shown,
        "definition": null });
    for token in ["", "made-up"] {
        let (status, _) = site
            .ask_setup(
                token,
                &acme_with("x@example.org", (Value::Null, Value::Null)),
                CANARY,
            )
            .await;
        assert_eq!(status, 401);
        assert_eq!(site.ask("/api/listing", token, &json!({})).await.0, 401);
        let find = json!({ "address": "https://acme.example" });
        assert_eq!(site.ask("/api/find", token, &find).await.0, 401);
        assert_eq!(site.ask("/api/begin", token, &act).await.0, 401);
        let invite = json!({ "act": "invite" });
        assert_eq!(site.ask("/api/begin", token, &invite).await.0, 401);
    }
    // A token shows the listing and is no signature: a device that was
    // never enrolled approves nothing with one.
    let token = site.open(&phone).await;
    let stranger = device(b"stranger");
    assert_eq!(site.act(&stranger, &token, act.clone()).await.0, 403);
    // Nor does a signature made on the web app's origin, by the owner's
    // own passkey.
    let mut elsewhere = phone;
    elsewhere.origin = "https://host.example.ts.net".into();
    assert_eq!(site.act(&elsewhere, &token, act.clone()).await.0, 403);
    assert_eq!(site.standing(), Standing::Unapproved);
    // The same device on the vault's page does.
    elsewhere.origin = AT.into();
    assert_eq!(site.act(&elsewhere, &token, act).await.0, 200);
    assert!(matches!(site.standing(), Standing::Approved { .. }));
}

#[tokio::test]
async fn a_signature_is_good_once_and_for_what_was_shown() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    site.add("me@example.org");
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let entry = site.listing(&token).await["entries"][0].clone();
    let act = json!({ "act": "approve", "handle": entry["handle"], "shown": entry["shown"],
        "definition": entry["definition"] });

    // A signature for one act, handed over under another's challenge.
    let (_, open) = site
        .ask("/api/begin", &token, &json!({ "act": "open" }))
        .await;
    let (_, approve) = site.ask("/api/begin", &token, &act).await;
    let mut body = site.signed(&phone, &open);
    body["challenge"] = approve["challenge"].clone();
    assert_eq!(site.ask("/api/finish", &token, &body).await.0, 403);

    // The entry made anew, with another account, after it was shown.
    let (_, said) = site.ask("/api/begin", &token, &act).await;
    let body = site.signed(&phone, &said);
    let handle = Handle::new("acme", Kind::Password).unwrap();
    site.service
        .with_store(|s, _, _| s.remove(&handle))
        .unwrap();
    site.add("stranger@example.org");
    let (status, why) = site.ask("/api/finish", &token, &body).await;
    assert_eq!(status, 409, "{why}");
    let remove = json!({ "act": "remove", "handle": entry["handle"], "shown": entry["shown"] });
    assert_eq!(site.act(&phone, &token, remove).await.0, 409);
    assert_eq!(site.standing(), Standing::Unapproved);

    // The same answer twice.
    let (_, said) = site
        .ask("/api/begin", &token, &json!({ "act": "open" }))
        .await;
    let body = site.signed(&phone, &said);
    assert_eq!(site.ask("/api/finish", &token, &body).await.0, 200);
    assert_eq!(site.ask("/api/finish", &token, &body).await.0, 403);
}

#[tokio::test]
async fn a_passkey_is_enrolled_by_a_code_and_a_code_is_good_once() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    let begin = |code: String| {
        let body = json!({ "code": code, "name": "phone" });
        let site = &site;
        async move { site.ask("/api/enrol/begin", "", &body).await }
    };
    assert_eq!(begin("00000-00000".into()).await.0, 403, "none was given");
    let code = site.door.invite().unwrap();
    assert_eq!(begin(code.to_lowercase().replace('-', " ")).await.0, 200);
    // Two devices begun under one code: the first to finish has it.
    let (_, first) = begin(code.clone()).await;
    let (_, second) = begin(code.clone()).await;
    let (phone, other) = (device(b"phone"), device(b"other"));
    assert_eq!(site.enrol_with(&phone, &first).await.0, 200);
    assert_eq!(site.enrol_with(&other, &second).await.0, 403);
    assert_eq!(begin(code).await.0, 403);
    // One begun under a code that another has since replaced.
    let old = site.door.invite().unwrap();
    let (_, said) = begin(old).await;
    let code = site.door.invite().unwrap();
    assert_eq!(site.enrol_with(&other, &said).await.0, 403);
    // Guesses end it, the right one after them included.
    for _ in 0..TRIES {
        assert_eq!(begin("00000-00000".into()).await.0, 403);
    }
    assert_eq!(begin(code).await.0, 403);

    // An enrolled device invites another, and one forgotten is refused.
    let token = site.open(&phone).await;
    let (status, said) = site.act(&phone, &token, json!({ "act": "invite" })).await;
    assert_eq!(status, 200, "{said}");
    let (_, said) = begin(said["code"].as_str().unwrap().into()).await;
    assert_eq!(site.enrol_with(&other, &said).await.0, 200);
    let keys = site.listing(&token).await["passkeys"].clone();
    let forget = json!({ "act": "forget", "id": keys[0]["id"] });
    assert_eq!(site.act(&other, &token, forget).await.0, 200);
    assert_eq!(
        site.ask("/api/listing", &token, &json!({})).await.0,
        401,
        "what the forgotten one opened is closed"
    );
    assert_eq!(site.act(&phone, "", json!({ "act": "open" })).await.0, 403);
    site.open(&other).await;
}

#[tokio::test]
async fn codes_challenges_and_open_listings_run_out() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static AHEAD: AtomicU64 = AtomicU64::new(0);
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    let ahead = |by: Duration| {
        AHEAD.fetch_add(by.as_secs() + 1, Ordering::SeqCst);
    };
    let tmp = tempfile::tempdir().unwrap();
    let site = site_with(tmp.path(), |door| {
        door.now = || *START + Duration::from_secs(AHEAD.load(Ordering::SeqCst));
    })
    .await;
    let phone = device(b"phone");
    assert_eq!(site.enrol(&phone).await.0, 200);

    let code = site.door.invite().unwrap();
    ahead(INVITED);
    let body = json!({ "code": code, "name": "late" });
    assert_eq!(site.ask("/api/enrol/begin", "", &body).await.0, 403);

    let (_, said) = site.ask("/api/begin", "", &json!({ "act": "open" })).await;
    let body = site.signed(&phone, &said);
    ahead(ASKED);
    assert_eq!(site.ask("/api/finish", "", &body).await.0, 403);

    let token = site.open(&phone).await;
    site.listing(&token).await;
    ahead(OPEN);
    assert_eq!(site.ask("/api/listing", &token, &json!({})).await.0, 401);
}

/// Every route, right and wrong, with what each answer must carry and must
/// not. The gate's line on cookies is over all of them.
#[tokio::test]
async fn no_answer_sets_a_cookie_or_can_be_framed_or_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let get = |path: &str| {
        site.http
            .get(format!("{}{path}", site.url))
            .header("host", "host.example.ts.net:8445")
    };
    let open = json!({ "act": "open" }).to_string();
    let requests = [
        (get("/"), 200),
        (get("/page.js"), 200),
        (get("/page.css"), 200),
        (get("/favicon.svg"), 200),
        (get("/inter-400.woff2"), 200),
        (get("/fonts/inter-400.woff2"), 404),
        (get("/elsewhere"), 404),
        (get("/api/listing").header(TOKEN, &token), 404),
        (site.http.get(&site.url), 421),
        // Both the right host and another.
        (get("/").header("host", "127.0.0.1:8445"), 421),
        (
            site.http
                .put(&site.url)
                .header("host", "host.example.ts.net:8445"),
            405,
        ),
        (
            site.post("/api/listing").header(TOKEN, &token).body("{}"),
            200,
        ),
        (site.post("/api/begin").body(open.clone()), 200),
        (site.post("/api/begin").body("{}"), 400),
        (site.post("/api/finish").body("{}"), 400),
        (site.post("/api/enrol/begin").body("{}"), 400),
        (site.post("/api/enrol/finish").body("{}"), 400),
        (site.post("/api/elsewhere").body("{}"), 404),
        (
            site.post("/api/setup").header(TOKEN, &token).body("{}"),
            403,
        ),
        (site.post("/api/begin").body("x".repeat(MAX_BODY + 1)), 413),
        // Another page's script, and a form, which needs no permission.
        (
            site.http
                .post(format!("{}/api/begin", site.url))
                .header("host", "host.example.ts.net:8445")
                .header("origin", "https://host.example.ts.net")
                .header("content-type", "application/json")
                .body(open.clone()),
            403,
        ),
        (
            site.http
                .post(format!("{}/api/begin", site.url))
                .header("host", "host.example.ts.net:8445")
                .header("origin", AT)
                .header("content-type", "text/plain")
                .body(open),
            403,
        ),
    ];
    for (at, (request, status)) in requests.into_iter().enumerate() {
        let answer = request.send().await.unwrap();
        assert_eq!(answer.status().as_u16(), status, "request {at}");
        let headers = answer.headers();
        assert!(!headers.contains_key("set-cookie"), "request {at}");
        let policy = headers["content-security-policy"].to_str().unwrap();
        assert!(policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'"));
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["x-content-type-options"], "nosniff");
    }
}

#[test]
fn the_page_has_a_port_of_its_own() {
    for bad in [
        "https://host.example.ts.net",
        "http://host.example.ts.net:8445",
    ] {
        assert!(Door::at(bad).is_err(), "{bad}");
    }
    assert_eq!(Door::at(AT).unwrap().port, 8445);
}

/// Nothing from the vault is ever markup, and nothing runs inline: the
/// policy would stop it, so a page that needed it would be broken.
#[test]
fn the_pages_files_keep_to_the_policy() {
    for sink in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
    ] {
        assert!(!SCRIPT.contains(sink), "{sink}");
    }
    for kept in [
        "localStorage",
        "sessionStorage",
        "document.cookie",
        "indexedDB",
    ] {
        assert!(!SCRIPT.contains(kept), "{kept}");
    }
    // Every file it names is one it serves, and none is anyone else's.
    for named in STYLE.split("url(\"").skip(1) {
        let named = named.split('"').next().unwrap();
        assert!(FONTS.iter().any(|(name, _)| *name == named), "{named}");
    }
    assert!(!ICON.contains("href") && !ICON.contains("url("));
    assert!(!STYLE.contains("//") && !STYLE.contains("@import"));
    for inline in ["style=", "onclick", "<style", "http://", "https://"] {
        assert!(!HTML.contains(inline), "{inline}");
    }
}

#[tokio::test]
async fn only_root_invites_or_forgets_from_the_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("v"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    let without = Service::new(store, OWNER).unwrap();
    let kind = |answer: &proto::Response| match answer {
        proto::Response::Refused { kind, .. } => Some(*kind),
        _ => None,
    };
    let not = Some(proto::RefusalKind::NotAllowed);
    let forget = || proto::Request::ForgetPasskey { id: "x".into() };
    assert_eq!(
        kind(&without.answer(OWNER, proto::Request::Invite, None)),
        not
    );
    assert_eq!(kind(&without.answer(OWNER, forget(), None)), not);
    // With no page there is nowhere to take a code.
    let answer = without.answer(0, proto::Request::Invite, None);
    assert_eq!(kind(&answer), Some(proto::RefusalKind::Invalid));
    // Nor with one that could not have its port.
    let mut door = Door::at(AT).unwrap();
    door.port = 0;
    let door = Arc::new(door);
    let with = without.door(door.clone());
    let answer = with.answer(0, proto::Request::Invite, None);
    assert_eq!(kind(&answer), Some(proto::RefusalKind::Invalid));
    let _listener = door.listen().await.unwrap();
    let answer = with.answer(0, proto::Request::Invite, None);
    assert!(matches!(answer, proto::Response::Invited { page, .. } if page == AT));
}

/// Whoever could write the file could approve, so one the vault did not
/// mark is refused, and is not taken for a vault with no passkeys.
#[test]
fn a_list_of_passkeys_the_vault_did_not_write_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path(), Key::from_bytes(&[1; 32]).unwrap());
    // The test's folder is open to others on some systems.
    let store = match store {
        Ok(store) => store,
        Err(_) => Store::open(&tmp.path().join("v"), Key::from_bytes(&[1; 32]).unwrap()).unwrap(),
    };
    let page = Page::parse(AT).unwrap();
    let asked = Challenge::of(&[0; 32], &Digest::of(b"x"));
    let key = |id: &[u8]| Enrolled {
        key: enrolled(&device(id).enrol(&asked), &page, &asked).unwrap(),
        name: "phone".into(),
        at: 1,
    };
    assert_eq!(store.passkeys().unwrap(), []);
    store.enrol(key(b"one")).unwrap();
    store.enrol(key(b"two")).unwrap();
    assert_eq!(store.passkeys().unwrap().len(), 2);
    let path = store.dir().join("passkeys.json");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replacen("phone", "stolen", 1)).unwrap();
    assert!(store.passkeys().is_err());
    assert!(store.enrol(key(b"three")).is_err(), "nor is it added to");
    assert!(
        store.list().unwrap().unreadable.is_empty(),
        "it is no entry"
    );
}

/// An opener that starts a script, with the site at its start page.
fn scripted(script: &crate::site::view::tests::Script) -> live::Opener {
    let script = script.clone();
    Arc::new(move |visit| {
        let script = script.clone();
        Box::pin(async move { script.view(visit.place).await })
    })
}

async fn looked(site: &Site, view: &str) -> (u16, Value) {
    let size = json!({ "width": 390, "height": 640 });
    for _ in 0..100 {
        let (status, said) = site.ask("/api/view/look", view, &size).await;
        if said["state"] != "starting" {
            return (status, said);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("it never started");
}

/// Opened by a signature over the site as shown, and driven by the device
/// that signed and no other.
#[tokio::test]
async fn a_live_view_takes_a_passkey_and_a_token_of_its_own() {
    let tmp = tempfile::tempdir().unwrap();
    let script = crate::site::view::tests::Script::default();
    let site = site_with(tmp.path(), |d| d.opener = Some(scripted(&script))).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let acme = crate::enrolled::tests::acme();
    site.service
        .with_store(|s, _, _| s.enrol_site(acme.clone(), None))
        .unwrap();
    let open = |shown: Digest| json!({ "act": "view", "name": "acme", "shown": shown });

    assert_eq!(
        site.ask("/api/begin", "", &open(acme.digest())).await.0,
        401
    );
    let stranger = device(b"stranger");
    assert_eq!(
        site.act(&stranger, &token, open(acme.digest())).await.0,
        403
    );
    assert_eq!(
        site.act(&phone, &token, open(Digest::of(b"other"))).await.0,
        409
    );
    assert!(
        script.asked.lock().unwrap().is_empty(),
        "nothing was started"
    );

    let (status, said) = site.act(&phone, &token, open(acme.digest())).await;
    assert_eq!(status, 200, "{said}");
    let view = said["view"].as_str().unwrap().to_string();
    let (status, said) = looked(&site, &view).await;
    assert_eq!((status, &said["state"]), (200, &json!("open")), "{said}");
    assert_eq!(said["picture"], "cGljdHVyZQ==");

    // The listing's token is not this one, and this is not the listing's.
    let hand = json!({ "do": "click", "x": 0.5, "y": 0.5 });
    for not in ["", "made-up", token.as_str()] {
        for path in ["look", "act", "fill", "check", "close"] {
            let (status, _) = site.ask(&format!("/api/view/{path}"), not, &hand).await;
            assert_eq!(status, 401, "{path}");
        }
    }
    assert_eq!(site.ask("/api/listing", &view, &json!({})).await.0, 401);
    assert!(script.was_asked("Input.insertText").is_empty());
    assert_eq!(site.ask("/api/view/act", &view, &hand).await.0, 200);
    assert_eq!(site.typed(&token, CANARY).await.0, 401);
    let (status, said) = site.typed(&view, CANARY).await;
    assert_eq!((status, said), (200, json!({ "done": true })));
    let typed = script.was_asked("Input.insertText");
    assert_eq!(typed, [json!({ "text": CANARY })]);
    // Inside JSON it is not taken, nor is it in what is said of that.
    let inside = json!({ "do": "text", "text": CANARY });
    let (status, said) = site.ask("/api/view/act", &view, &inside).await;
    assert_eq!(status, 400);
    assert!(!said.to_string().contains(CANARY));

    // Another opening takes its place.
    let (_, said) = site.act(&phone, &token, open(acme.digest())).await;
    let second = said["view"].as_str().unwrap().to_string();
    assert_eq!(looked(&site, &view).await.0, 401);
    assert_eq!(looked(&site, &second).await.1["state"], "open");

    // It closes by itself once the account shows, and then does nothing.
    script
        .signed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (_, said) = looked(&site, &second).await;
    assert_eq!(
        (&said["state"], &said["why"]),
        (&json!("closed"), &json!("You are signed in."))
    );
    assert_eq!(site.typed(&second, CANARY).await.0, 409);
    assert_eq!(script.was_asked("Input.insertText").len(), 1);
}

/// The vault does nothing in a window but pass on what the owner does, and
/// that the owner says they are signed in is not taken for it: the vault's own
/// browser is asked, once the window has closed.
#[tokio::test]
async fn a_window_is_the_owners_and_what_came_of_it_is_the_vaults_to_see() {
    let tmp = tempfile::tempdir().unwrap();
    let script = crate::site::view::tests::Script::default();
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let windows: live::Windows = {
        let asked = asked.clone();
        Arc::new(move |site, size| {
            asked
                .lock()
                .unwrap()
                .push(format!("{} {size:?}", site.name));
            let window = crate::site::window::tests::scripted(asked.clone());
            Box::pin(async move { Ok(window) })
        })
    };
    // The site is free for the vault's browser only once the window has ended.
    let opener: live::Opener = {
        let (asked, script) = (asked.clone(), script.clone());
        Arc::new(move |visit| {
            let ended = asked.lock().unwrap().last().is_some_and(|a| a == "end");
            assert!(ended, "the vault opened the site beside the window");
            scripted(&script)(visit)
        })
    };
    let site = site_with(tmp.path(), |d| {
        d.opener = Some(opener);
        d.windows = Some(windows);
    })
    .await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let acme = crate::enrolled::tests::acme();
    site.service
        .with_store(|s, _, _| s.enrol_site(acme.clone(), None))
        .unwrap();
    let open = |shown: Digest| json!({ "act": "sign_in", "name": "acme", "shown": shown, "width": 900, "height": 700 });
    let other = site.act(&phone, &token, open(Digest::of(b"other"))).await;
    assert_eq!(other.0, 409);
    assert!(asked.lock().unwrap().is_empty(), "a window was opened");

    for signed_in in [false, true] {
        asked.lock().unwrap().clear();
        let (status, said) = site.act(&phone, &token, open(acme.digest())).await;
        assert_eq!(status, 200, "{said}");
        let view = said["view"].as_str().unwrap().to_string();
        let (_, said) = looked(&site, &view).await;
        assert_eq!(
            (&said["state"], &said["window"]),
            (&json!("open"), &json!(true))
        );
        assert_eq!(said["picture"], STANDARD.encode("picture 1"));
        let hand = json!({ "do": "click", "x": 0.5, "y": 0.5 });
        assert_eq!(site.ask("/api/view/act", &token, &hand).await.0, 401);
        assert_eq!(site.ask("/api/view/act", &view, &hand).await.0, 200);
        assert_eq!(site.typed(&view, "abc").await.0, 200);
        // What it has seen is named in words, and it is sent the next.
        let seen = json!({ "width": 390, "height": 640, "seen": said["seen"] });
        let (_, said) = site.ask("/api/view/look", &view, &seen).await;
        assert_eq!(said["picture"], STANDARD.encode("picture 3"));
        // The stored login does not go into a page nothing vouches for.
        assert_eq!(site.ask("/api/view/fill", &view, &json!({})).await.0, 409);

        let signed = &script.signed;
        signed.store(signed_in, std::sync::atomic::Ordering::SeqCst);
        let (status, said) = site.ask("/api/view/check", &view, &json!({})).await;
        assert_eq!((status, &said["state"]), (200, &json!("checking")));
        assert_eq!(site.typed(&view, "late").await.0, 409);
        let mut said = Value::Null;
        for _ in 0..600 {
            said = site.ask("/api/view/look", &view, &seen).await.1;
            if said["state"] != "checking" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let why = said["why"].as_str().unwrap_or_default();
        assert_eq!(
            why.starts_with("The vault is signed in"),
            signed_in,
            "{said}"
        );
        assert_eq!(why.contains("not signed in"), !signed_in, "{said}");
        let click = "Click { x: 0.5, y: 0.5 }";
        let typed = "Type { text: \"abc\" }";
        let all = asked.lock().unwrap().clone();
        assert_eq!(all, ["acme (900, 700)", click, typed, "end"]);
    }
}

/// The site is removed, or every view ended, after the owner has said they are
/// signed in and before the vault has looked. The window is closed, and the
/// vault does not open the site and make it a profile again.
#[tokio::test(start_paused = true)]
async fn a_site_removed_before_the_vault_has_looked_is_not_opened_again() {
    for removed in [true, false] {
        let lives = live::Lives::default();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let note = |what: &'static str| {
            let asked = asked.clone();
            move || asked.lock().unwrap().push(what.into())
        };
        let windows: live::Windows = {
            let asked = asked.clone();
            Arc::new(move |_, _| {
                let window = crate::site::window::tests::scripted(asked.clone());
                Box::pin(async move { Ok(window) })
            })
        };
        let opener: live::Opener = {
            let opened = note("opened");
            Arc::new(move |_| {
                opened();
                Box::pin(async { anyhow::bail!("a removed site was opened") })
            })
        };
        let forgetter: live::Forgetter = {
            let deleted = note("deleted");
            Arc::new(move |_| {
                deleted();
                Box::pin(async { Ok(()) })
            })
        };
        let acme = crate::enrolled::tests::acme();
        let signings = crate::signing::Signings::default;
        let said = lives
            .open_window(acme.clone(), (900, 700), windows, opener, signings())
            .unwrap();
        let token = Digest::of(said["view"].as_str().unwrap().as_bytes());
        tokio::time::sleep(Duration::from_secs(1)).await;

        // Whoever removes it is first in line, and the owner's word comes
        // while they wait.
        let turn = lives.hold_starting().await;
        let forgetting = tokio::spawn({
            let lives = lives.clone();
            async move { lives.forget("acme".into(), forgetter, signings()).await }
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        let said = lives.check(&token, signings()).await.unwrap();
        assert_eq!(said["state"], "checking");
        if !removed {
            forgetting.abort();
            lives.end_all();
        }
        drop(turn);
        tokio::time::sleep(Duration::from_secs(60)).await;
        let all = asked.lock().unwrap().clone();
        match removed {
            true => {
                forgetting.await.unwrap().unwrap();
                assert_eq!(all, ["end", "deleted"]);
            }
            false => assert_eq!(all, ["end"]),
        }
    }
}

#[tokio::test]
async fn a_vault_with_no_browser_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let acme = crate::enrolled::tests::acme();
    site.service
        .with_store(|s, _, _| s.enrol_site(acme.clone(), None))
        .unwrap();
    let open = json!({ "act": "view", "name": "acme", "shown": acme.digest() });
    let (status, said) = site.act(&phone, &token, open).await;
    assert_eq!(status, 409);
    assert!(said["error"].as_str().unwrap().contains("--site"));
}

/// With nobody looking, and with somebody looking all along.
#[tokio::test(start_paused = true)]
async fn a_live_view_ends_when_nobody_looks_and_when_its_time_is_up() {
    for (looks, why) in [(false, "Nobody was looking."), (true, "Its time was up.")] {
        let lives = live::Lives::default();
        let script = crate::site::view::tests::Script::default();
        let acme = crate::enrolled::tests::acme();
        let said = lives
            .open(acme, scripted(&script), Default::default())
            .unwrap();
        let token = HeaderValue::from_str(said["view"].as_str().unwrap()).unwrap();
        let token = lives.is(Some(&token)).unwrap();
        let screen = || read(br#"{"width":390,"height":640}"#).unwrap();
        let began = tokio::time::Instant::now();
        let ended = loop {
            tokio::time::sleep(Duration::from_secs(if looks { 5 } else { 100 })).await;
            let said = lives.look(&token, screen()).await.unwrap();
            if said["state"] == "closed" {
                break said["why"].clone();
            }
            assert!(
                looks && began.elapsed() < Duration::from_secs(16 * 60),
                "still open"
            );
        };
        assert_eq!(ended, why);
    }
}

/// The owner's button puts the stored login in and presses nothing. Not
/// without the entry's approval, and only at the entry's own origins.
#[tokio::test]
async fn the_stored_login_is_filled_in_for_the_owner_to_send() {
    let tmp = tempfile::tempdir().unwrap();
    let script = crate::site::view::tests::Script::default();
    *script.page.lock().unwrap() = Some(json!({
        "origin": "https://login.acme.example", "presses": ["Log in"],
        "fields": [{ "kind": "email" }, { "kind": "password" }],
    }));
    let site = site_with(tmp.path(), |d| d.opener = Some(scripted(&script))).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let all = acme_with("me@example.org", (Value::Null, Value::Null));
    let acme = crate::enrolled::tests::acme();
    let (handle, mut entry) = {
        let entry: NewEntry = serde_json::from_value(all["entry"].clone()).unwrap();
        (entry.handle.clone(), entry)
    };
    entry.origins = vec![serde_json::from_value(json!("https://login.acme.example")).unwrap()];
    site.service.with_store(|s, _, now| {
        s.enrol_site(acme.clone(), None).unwrap();
        let secret = Secret::new(CANARY.as_bytes().to_vec()).unwrap();
        s.add(entry, secret, now).unwrap();
    });
    let open = json!({ "act": "view", "name": "acme", "shown": acme.digest() });
    let (_, said) = site.act(&phone, &token, open).await;
    let view = said["view"].as_str().unwrap().to_string();
    assert_eq!(looked(&site, &view).await.0, 200);
    let fill = json!({});
    let (status, said) = site.ask("/api/view/fill", &view, &fill).await;
    assert_eq!(status, 409, "not approved: {said}");
    assert!(script.was_asked("Runtime.callFunctionOn").is_empty());
    site.service
        .with_store(|s, _, now| s.approve(&handle, &crate::service::listed_only(), now))
        .unwrap();
    let (status, said) = site.ask("/api/view/fill", &view, &fill).await;
    assert_eq!((status, &said), (200, &json!({ "done": true })));
    let filled = script.was_asked("Runtime.callFunctionOn");
    let typed: Vec<_> = filled.iter().map(|f| &f["arguments"][1]["value"]).collect();
    assert_eq!(typed, [&json!("me@example.org"), &json!(CANARY)]);
    for one in &filled {
        let only = &one["arguments"][2]["value"];
        assert_eq!(*only, json!(["https://login.acme.example"]));
    }
    assert!(
        script.was_asked("Input.dispatchKeyEvent").is_empty(),
        "sent"
    );
}

/// A page that looks as it did is waited on, and one that changed is not.
#[tokio::test]
async fn a_picture_is_sent_when_it_is_another() {
    let lives = live::Lives::default();
    let script = crate::site::view::tests::Script::default();
    let acme = crate::enrolled::tests::acme();
    let said = lives.open(acme, scripted(&script), Default::default());
    let token = HeaderValue::from_str(said.unwrap()["view"].as_str().unwrap()).unwrap();
    let token = lives.is(Some(&token)).unwrap();
    let ask = |seen: &Value| {
        let asked = json!({ "width": 390, "height": 640, "seen": seen });
        read(asked.to_string().as_bytes()).unwrap()
    };
    let mut first = Value::Null;
    for _ in 0..100 {
        first = lives.look(&token, ask(&Value::Null)).await.unwrap();
        if first["state"] == "open" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let laid_out = script.was_asked("Emulation.setDeviceMetricsOverride");
    assert_eq!(laid_out.last().unwrap()["deviceScaleFactor"], 0);
    let (lives, token) = (&lives, &token);
    let timed = |seen: Value| {
        let asked = ask(&seen);
        async move {
            let from = std::time::Instant::now();
            let said = lives.look(token, asked).await.unwrap();
            (from.elapsed(), said["seen"].clone())
        }
    };
    let (took, same) = timed(first["seen"].clone()).await;
    assert_eq!(same, first["seen"]);
    assert!(took > Duration::from_secs(1), "{took:?}");
    let (took, _) = timed(json!(Digest::of(b"another"))).await;
    assert!(took < Duration::from_secs(1), "{took:?}");
}

/// A list of sites the vault did not write is said to be that, and never to
/// be no sites; the entries are still there.
#[tokio::test]
async fn sites_that_cannot_be_read_are_not_shown_as_none() {
    let tmp = tempfile::tempdir().unwrap();
    let site = site(tmp.path()).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    site.add("me@example.org");
    let token = site.open(&phone).await;
    assert_eq!(site.listing(&token).await["sites_unreadable"], Value::Null);
    let forged = json!({ "version": 1, "list": [], "mark": "x" });
    std::fs::write(tmp.path().join("vault/sites.json"), forged.to_string()).unwrap();
    let said = site.listing(&token).await;
    assert!(said["sites_unreadable"]
        .as_str()
        .unwrap()
        .contains("sites.json"));
    assert_eq!(said["entries"].as_array().unwrap().len(), 1);
    assert!(SCRIPT.contains("if (sites_unreadable)"));
}

/// A phone that locks as it says "I am signed in" takes its request with
/// it, and not the sign-in.
#[tokio::test(start_paused = true)]
async fn a_browser_closes_whole_though_nobody_waits_for_it() {
    let lives = live::Lives::default();
    let script = crate::site::view::tests::Script {
        closes_in: Duration::from_secs(5),
        ..Default::default()
    };
    let acme = crate::enrolled::tests::acme();
    let said = lives
        .open(acme, scripted(&script), Default::default())
        .unwrap();
    let token = HeaderValue::from_str(said["view"].as_str().unwrap()).unwrap();
    let token = lives.is(Some(&token)).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let gone = tokio::time::timeout(Duration::from_millis(100), lives.stop(&token)).await;
    assert!(gone.is_err(), "the request was not waiting");
    let closed = || script.closed.load(std::sync::atomic::Ordering::SeqCst);
    assert!(!closed());
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(closed(), "it was let go of half way");
}

/// Removing a site signs the vault out of it: its browser is closed first,
/// and what could not be deleted is said, never passed over.
#[tokio::test]
async fn a_removed_site_is_forgotten_after_its_browser_has_closed() {
    for stays in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let script = crate::site::view::tests::Script {
            closes_in: Duration::from_millis(300),
            ..Default::default()
        };
        let asked: Arc<Mutex<Vec<(String, bool)>>> = Arc::default();
        let (closed, log) = (script.closed.clone(), asked.clone());
        let forgetter: live::Forgetter = Arc::new(move |name| {
            let closed = closed.load(std::sync::atomic::Ordering::SeqCst);
            log.lock().unwrap().push((name, closed));
            let tries = log.lock().unwrap().len();
            Box::pin(async move {
                // Busy at first, as a disk is that is just let go.
                match !stays && tries > 1 {
                    true => Ok(()),
                    false => Err(crate::site::Busy.into()),
                }
            })
        });
        let site = site_with(tmp.path(), |door| {
            door.opener = Some(scripted(&script));
            door.forgetter = Some(forgetter);
        })
        .await;
        let phone = device(b"phone");
        site.enrol(&phone).await;
        let token = site.open(&phone).await;
        let acme = crate::enrolled::tests::acme();
        let shown = json!(acme.digest());
        site.service
            .with_store(|s, _, _| s.enrol_site(acme.clone(), None))
            .unwrap();
        let view = json!({ "act": "view", "name": "acme", "shown": shown });
        let (_, said) = site.act(&phone, &token, view).await;
        let view = said["view"].as_str().unwrap().to_string();
        assert_eq!(looked(&site, &view).await.1["state"], "open");

        let drop = json!({ "act": "drop_site", "name": "acme", "shown": shown, "password": null });
        let (status, said) = site.act(&phone, &token, drop).await;
        assert_eq!((status, &said["done"]), (200, &json!("dropped")), "{said}");
        assert_eq!(said["left"].is_string(), stays, "{said}");
        assert_eq!(site.listing(&token).await["sites"], json!([]));
        let asked = asked.lock().unwrap().clone();
        assert!(asked.len() > 1, "it was not tried again");
        assert!(asked.iter().all(|a| *a == ("acme".to_string(), true)));
        assert_eq!(looked(&site, &view).await.1["state"], "closed");
    }
}

/// Setting up a site whose name an earlier one had takes over nothing of
/// it, and changing a site deletes nothing.
#[tokio::test]
async fn a_new_site_starts_with_nothing_of_an_earlier_one_of_its_name() {
    let tmp = tempfile::tempdir().unwrap();
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let fails = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (log, failing) = (asked.clone(), fails.clone());
    let forgetter: live::Forgetter = Arc::new(move |name| {
        log.lock().unwrap().push(name);
        let fails = failing.load(std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            anyhow::ensure!(!fails, "the disk is on fire");
            Ok(())
        })
    });
    let site = site_with(tmp.path(), |door| door.forgetter = Some(forgetter)).await;
    let phone = device(b"phone");
    site.enrol(&phone).await;
    let token = site.open(&phone).await;
    let new = acme_with("me@example.org", (Value::Null, Value::Null));
    // Signed by a passkey the vault does not know, it deletes nothing.
    let stranger = device(b"another");
    let (status, _) = site.set_up(&stranger, &token, &new, CANARY).await;
    assert_eq!(status, 403);
    assert_eq!(asked.lock().unwrap().len(), 0, "deleted unsigned");
    let (status, said) = site.set_up(&phone, &token, &new, CANARY).await;
    assert_eq!(status, 409, "{said}");
    assert!(said.to_string().contains("on fire"), "{said}");
    let now = site.listing(&token).await;
    assert_eq!((&now["sites"], &now["entries"]), (&json!([]), &json!([])));
    assert_eq!(asked.lock().unwrap().len(), 1, "tried again for nothing");

    fails.store(false, std::sync::atomic::Ordering::SeqCst);
    let (status, said) = site.set_up(&phone, &token, &new, CANARY).await;
    assert_eq!(status, 200, "{said}");
    assert_eq!(*asked.lock().unwrap(), ["acme", "acme"]);
    let now = site.listing(&token).await;
    let was = (
        now["sites"][0]["shown"].clone(),
        now["entries"][0]["shown"].clone(),
    );
    let changed = acme_with("other@example.org", was);
    let (status, said) = site.set_up(&phone, &token, &changed, CANARY).await;
    assert_eq!(status, 200, "{said}");
    // Nor by claiming that a site on the list is new.
    assert_eq!(site.set_up(&phone, &token, &new, CANARY).await.0, 409);
    assert_eq!(
        asked.lock().unwrap().len(),
        2,
        "a listed site was signed out"
    );
}

/// Whoever asks is sent to a page that is there, or told there is none.
#[tokio::test]
async fn the_pages_address_is_given_only_once_it_listens() {
    let tmp = tempfile::tempdir().unwrap();
    let store = || Store::open(&tmp.path().join("v"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    let address =
        |service: &Service, who: u32| match service.answer(who, proto::Request::Page, None) {
            proto::Response::Page {
                address,
                configured,
            } => (address, configured),
            other => panic!("{other:?}"),
        };
    assert_eq!(
        address(&Service::new(store(), OWNER).unwrap(), OWNER),
        (None, false)
    );
    let mut door = Door::at(AT).unwrap();
    door.port = 0;
    let door = Arc::new(door);
    let service = Service::new(store(), OWNER).unwrap().door(door.clone());
    assert_eq!(
        address(&service, OWNER),
        (None, true),
        "not the same as none"
    );
    let _listener = door.listen().await.unwrap();
    assert_eq!(address(&service, OWNER), (Some(AT.to_string()), true));
    let stranger = service.answer(OWNER + 1, proto::Request::Page, None);
    assert!(matches!(stranger, proto::Response::Refused { .. }));
}

/// Over the socket: only the owner, only a site that is set up, only with
/// an approved entry, and the browser is closed whatever comes of it.
#[tokio::test(start_paused = true)]
async fn a_site_is_signed_in_to_only_with_what_the_owner_approved() {
    use crate::signing::Step;
    let tmp = tempfile::tempdir().unwrap();
    let script = crate::site::view::tests::Script::default();
    let opener = scripted(&script);
    let site = site_with(tmp.path(), |d| d.opener = Some(opener)).await;
    let sign_in = || site.service.sign_in("acme");
    let owner = |answer: proto::Response| match answer {
        proto::Response::SignIn {
            step: Step::Owner { why },
        } => why,
        other => panic!("{other:?}"),
    };
    let opened = || !script.asked.lock().unwrap().is_empty();

    assert!(
        matches!(sign_in().await, proto::Response::Refused { .. }),
        "no such site"
    );
    let acme = crate::enrolled::tests::acme();
    site.service
        .with_store(|s, _, _| s.enrol_site(acme, None))
        .unwrap();
    owner(sign_in().await);
    site.add("me@example.org");
    assert!(
        owner(sign_in().await).contains("approve"),
        "added, and not approved"
    );
    assert!(
        !opened(),
        "a site was opened for an entry that is not approved"
    );

    site.service.with_store(|store, _, now| {
        let handle = Handle::new("acme", Kind::Password).unwrap();
        store
            .approve(&handle, &crate::service::listed_only(), now)
            .unwrap();
    });
    // The page has nothing to fill in.
    assert!(owner(sign_in().await).contains("nothing to sign in with"));
    assert!(opened() && script.closed.swap(false, Ordering::SeqCst));
    // Still signed in from before: no value leaves the store.
    script.signed.store(true, Ordering::SeqCst);
    let said = sign_in().await;
    assert_eq!(
        said,
        proto::Response::SignIn {
            step: Step::SignedIn
        }
    );
    assert!(script.closed.load(Ordering::SeqCst));
    let uses = site
        .service
        .with_store(|s, _, _| s.list().unwrap().entries[0].counters.uses);
    assert_eq!(uses, 0);
    // Waiting for a choice, and the owner opens the site: the owner has it.
    script.signed.store(false, Ordering::SeqCst);
    script.closed.store(false, Ordering::SeqCst);
    *script.page.lock().unwrap() = Some(json!({
        "origin": "https://acme.example", "fields": [{ "kind": "password" }], "presses": [],
    }));
    let said = sign_in().await;
    let proto::Response::SignIn {
        step: Step::Choose { turn, .. },
    } = said
    else {
        panic!("{said:?}");
    };
    assert!(
        matches!(sign_in().await, proto::Response::Refused { .. }),
        "one at a time"
    );
    site.service.signings.give_way("other").await;
    assert!(!script.closed.load(Ordering::SeqCst));
    site.service.signings.give_way("acme").await;
    assert!(script.closed.load(Ordering::SeqCst));
    let entry = password;
    let password = || crate::site::signin::Form {
        password: Some(0),
        ..Default::default()
    };
    let over = site.service.sign_in_with(&turn, &password()).await;
    assert!(matches!(over, proto::Response::Refused { .. }));
    // A password that did not sign in is not typed again by asking again,
    // and its place is not taken out of the store to find that out.
    for (typed, says) in [(1, "may be wrong"), (1, "not tried again yet")] {
        let proto::Response::SignIn {
            step: Step::Choose { turn, .. },
        } = sign_in().await
        else {
            panic!("no choice");
        };
        let why = owner(site.service.sign_in_with(&turn, &password()).await);
        assert!(why.contains(says), "{why}");
        let uses = site
            .service
            .with_store(|s, _, _| s.list().unwrap().entries[0].counters.uses);
        assert_eq!(uses, typed);
    }
    // The owner has signed in by hand meanwhile: no password is needed.
    script.signed.store(true, Ordering::SeqCst);
    let said = sign_in().await;
    assert_eq!(
        said,
        proto::Response::SignIn {
            step: Step::SignedIn
        }
    );
    script.signed.store(false, Ordering::SeqCst);
    // A choice nobody makes closes the site.
    script.closed.store(false, Ordering::SeqCst);
    assert!(matches!(
        sign_in().await,
        proto::Response::SignIn {
            step: Step::Choose { .. }
        }
    ));
    tokio::time::sleep(Duration::from_secs(170)).await;
    assert!(!script.closed.load(Ordering::SeqCst));
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(script.closed.load(Ordering::SeqCst));
    // The password is taken, the site asks for a code, and there is none.
    // Until there is one, the password is not typed again.
    let uses = || {
        site.service
            .with_store(|s, _, _| s.list().unwrap().entries[0].counters.uses)
    };
    let page = |document: &str| {
        Some(json!({
            "document": document, "title": document, "origin": "https://acme.example",
            "fields": [{ "kind": "password" }], "presses": [],
        }))
    };
    let start = || async {
        *script.page.lock().unwrap() = page("L");
        match sign_in().await {
            proto::Response::SignIn {
                step: Step::Choose { turn, .. },
            } => turn,
            other => panic!("{other:?}"),
        }
    };
    let moves_on = || async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        *script.page.lock().unwrap() = page("M");
    };
    let code = crate::site::signin::Form {
        code: Some(0),
        ..Default::default()
    };
    // Nobody finishes one whose password was typed: it has failed too.
    tokio::time::sleep(Duration::from_secs(3601)).await;
    let turn = start().await;
    let form = password();
    let (next, ()) = tokio::join!(site.service.sign_in_with(&turn, &form), moves_on());
    let next_is_a_choice = matches!(
        &next,
        proto::Response::SignIn {
            step: Step::Choose { .. }
        }
    );
    assert!(next_is_a_choice, "{next:?}");
    assert_eq!(uses(), 2);
    tokio::time::sleep(Duration::from_secs(190)).await;
    let turn = start().await;
    let why = owner(site.service.sign_in_with(&turn, &password()).await);
    assert!(why.contains("not tried again yet"), "{why}");
    // An hour on, the same, and it is the code that is missing.
    tokio::time::sleep(Duration::from_secs(3601)).await;
    let turn = start().await;
    let (next, ()) = tokio::join!(site.service.sign_in_with(&turn, &form), moves_on());
    let proto::Response::SignIn {
        step: Step::Choose { turn, .. },
    } = next
    else {
        panic!("{next:?}");
    };
    owner(site.service.sign_in_with(&turn, &code).await);
    let turn = start().await;
    let why = owner(site.service.sign_in_with(&turn, &password()).await);
    assert!(why.contains("not tried again yet"), "{why}");
    assert_eq!(uses(), 3);
    // A code that is not taken rests as a password does.
    let mut seed = entry("me@example.org");
    seed.handle = Handle::new("acme", Kind::TotpSeed).unwrap();
    site.service.with_store(|store, _, now| {
        let value = Secret::new(b"GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".to_vec()).unwrap();
        store.add(seed.clone(), value, now).unwrap();
        store
            .approve(&seed.handle, &crate::service::listed_only(), now)
            .unwrap();
    });
    // With the code there, the password is worth typing again.
    let turn = start().await;
    let why = owner(site.service.sign_in_with(&turn, &password()).await);
    assert!(why.contains("may be wrong"), "{why}");
    for says in ["may be wrong", "setup key did not finish"] {
        let proto::Response::SignIn {
            step: Step::Choose { turn, .. },
        } = sign_in().await
        else {
            panic!("no choice");
        };
        let why = owner(site.service.sign_in_with(&turn, &code).await);
        assert!(why.contains(says), "{why}");
    }
    // A choice for a sign-in that is over goes nowhere.
    let late = site.service.sign_in_with("x", &Default::default()).await;
    assert!(matches!(late, proto::Response::Refused { .. }));
    for request in [
        proto::Request::SignIn {
            site: "acme".into(),
        },
        proto::Request::SignInWith {
            turn: "x".into(),
            form: Default::default(),
        },
    ] {
        assert!(!site.service.may(OWNER + 1, &request));
    }
}

/// As mecha asks: the relay's two methods, over the vault's own socket.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_goes_through_the_relay_and_the_socket() {
    let tmp = tempfile::tempdir().unwrap();
    let script = crate::site::view::tests::Script::default();
    *script.page.lock().unwrap() = Some(json!({
        "origin": "https://acme.example", "fields": [{ "kind": "password", "label": "Password" }],
        "presses": ["Sign in"],
    }));
    use std::os::unix::fs::MetadataExt;
    // Root may ask anything, and the owner must be someone else.
    let me = std::fs::metadata(tmp.path()).unwrap().uid();
    let store = Store::open(
        &tmp.path().join("vault"),
        Key::from_bytes(&[1; 32]).unwrap(),
    )
    .unwrap();
    let mut door = Door::at(AT).unwrap();
    door.opener = Some(scripted(&script));
    let owner = if me == 0 { OWNER } else { me };
    let service = Service::new(store, owner).unwrap().door(Arc::new(door));
    service.with_store(|store, _, now| {
        store
            .enrol_site(crate::enrolled::tests::acme(), None)
            .unwrap();
        let secret = Secret::new(CANARY.as_bytes().to_vec()).unwrap();
        let entry = password("me@example.org");
        store.add(entry.clone(), secret, now).unwrap();
        store
            .approve(&entry.handle, &crate::service::listed_only(), now)
            .unwrap();
    });
    let socket = tmp.path().join("vault.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    tokio::spawn(crate::service::serve(
        listener,
        Arc::new(service),
        std::future::pending(),
    ));
    let ask = |method: &str, params: Value| {
        let line = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let (line, socket) = (line.to_string(), socket.clone());
        async move {
            let answered = tokio::task::spawn_blocking(move || {
                let mut out = Vec::new();
                crate::relay::serve(std::io::Cursor::new(line), &mut out, &socket).unwrap();
                out
            });
            let out = answered.await.unwrap();
            assert!(!String::from_utf8_lossy(&out).contains(CANARY));
            serde_json::from_slice::<Value>(&out).unwrap()
        }
    };
    use crate::relay::{SIGN_IN, SIGN_IN_WITH};
    let said = ask(SIGN_IN, json!({ "site": "acme" })).await;
    let step = &said["result"];
    assert_eq!(step["at"], "choose", "{said}");
    assert_eq!(step["reading"]["fields"][0]["label"], "Password");
    let turn = step["turn"].clone();
    for not in [
        json!({}),
        json!({ "site": "acme", "origin": "https://x.example" }),
    ] {
        assert_eq!(ask(SIGN_IN, not).await["error"]["code"], -32602);
    }
    let bad = json!({ "turn": turn, "form": { "password": 0, "text": "x" } });
    assert_eq!(ask(SIGN_IN_WITH, bad).await["error"]["code"], -32602);
    script.signed.store(true, Ordering::SeqCst);
    let form = json!({ "turn": turn, "form": { "password": 0, "press": 0 } });
    let said = ask(SIGN_IN_WITH, form.clone()).await;
    assert_eq!(said["result"], json!({ "at": "signed_in" }), "{said}");
    assert!(script.closed.load(Ordering::SeqCst));
    assert!(ask(SIGN_IN_WITH, form).await["error"]["message"].is_string());
}

/// A site opened to be read: only with what the owner approved, only while
/// it shows their account, one at a time, and never past the owner's own
/// wish for it. Whatever ends it, the browser is closed.
#[tokio::test(start_paused = true)]
async fn a_site_is_read_until_it_ends_or_the_owner_wants_it() {
    use crate::reading::Read;
    use crate::site::Step;
    let tmp = tempfile::tempdir().unwrap();
    let script = crate::site::view::tests::Script::default();
    let opener = scripted(&script);
    let site = site_with(tmp.path(), |d| d.opener = Some(opener)).await;
    let service = &site.service;
    let open = || service.read_site("acme");
    let of = |answer: proto::Response| match answer {
        proto::Response::Read { read } => read,
        other => panic!("{other:?}"),
    };
    let refused = |answer: proto::Response| matches!(answer, proto::Response::Refused { .. });
    let turn_of = |read: Read| match read {
        Read::Page { turn, page, .. } => (turn, page),
        other => panic!("{other:?}"),
    };
    let why = |read: Read| match read {
        Read::Over { why } => why,
        other => panic!("{other:?}"),
    };
    let closed = || script.closed.swap(false, Ordering::SeqCst);

    assert!(refused(open().await), "no such site");
    let acme = crate::enrolled::tests::acme();
    service
        .with_store(|s, _, _| s.enrol_site(acme, None))
        .unwrap();
    site.add("me@example.org");
    assert!(why(of(open().await)).contains("approve"));
    assert!(script.asked.lock().unwrap().is_empty(), "it was opened");
    let handle = Handle::new("acme", Kind::Password).unwrap();
    service.with_store(|store, _, now| {
        let listed = crate::service::listed_only();
        store.approve(&handle, &listed, now).unwrap();
    });
    assert_eq!(of(open().await), Read::SignedOut);
    assert!(closed());

    script.signed.store(true, Ordering::SeqCst);
    *script.words.lock().unwrap() = "Two orders".into();
    let (turn, page) = turn_of(of(open().await));
    assert!(page.contains("Two orders"), "{page}");
    // It is the reading's own browser, with the rule on it.
    assert!(!script
        .was_asked("Network.setBypassServiceWorker")
        .is_empty());
    assert!(refused(open().await), "one at a time");
    assert!(refused(service.sign_in("acme").await));
    let read = |turn: String| async move { of(service.read_step(&turn, &Step::Read).await) };
    assert!(why(read("another".into()).await).contains("over"));
    turn_of(read(turn.clone()).await);
    service.signings.give_way("other").await;
    assert!(!closed());

    // The owner opens the site while a page is being waited for.
    script.hangs.store(true, Ordering::SeqCst);
    let began = tokio::time::Instant::now();
    let give_way = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        service.signings.give_way("acme").await;
        assert!(closed(), "given way to before it was closed");
    };
    let (answer, ()) = tokio::join!(read(turn.clone()), give_way);
    assert!(why(answer).contains("the owner"));
    assert!(
        began.elapsed() < Duration::from_secs(5),
        "it was waited for"
    );
    script.hangs.store(false, Ordering::SeqCst);
    assert!(why(read(turn).await).contains("over"));

    // The password on a page, as it is or as JSON writes it, ends it.
    let (turn, _) = turn_of(of(open().await));
    let secret = service.with_store(|s, _, _| {
        let listed = crate::service::listed_only();
        let taken = s.take(&handle, &listed, 1).unwrap().1;
        String::from_utf8(taken.expose().to_vec()).unwrap()
    });
    *script.words.lock().unwrap() = format!("your password is {secret}.");
    let ended = why(read(turn).await);
    assert!(ended.contains("stored password") && !ended.contains(&secret));
    assert!(closed());
    *script.words.lock().unwrap() = "Two orders".into();

    // And in what a page tried to send, which is told to the model too.
    let (turn, _) = turn_of(of(open().await));
    script.says.lock().unwrap().push(json!({
        "method": "Fetch.requestPaused", "sessionId": "S",
        "params": {"requestId": "R", "frameId": "T", "request": {
            "method": "POST", "url": format!("https://app.acme.example/try/{secret}"),
        }},
    }));
    let mut last = read(turn.clone()).await;
    for _ in 0..50 {
        if matches!(last, Read::Over { .. }) {
            break;
        }
        assert!(!format!("{last:?}").contains(&secret), "handed over");
        tokio::time::sleep(Duration::from_millis(20)).await;
        last = read(turn.clone()).await;
    }
    assert!(why(last).contains("stored password"));
    assert!(closed());

    // Asked to end, left alone, and gone on with for too long.
    let (turn, _) = turn_of(of(open().await));
    service.read_end("another").await;
    assert!(!closed());
    service.read_end(&turn).await;
    assert!(closed());
    let (turn, _) = turn_of(of(open().await));
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_secs(4 * 60)).await;
        turn_of(read(turn.clone()).await);
    }
    tokio::time::sleep(Duration::from_secs(6 * 60)).await;
    assert!(closed(), "left alone");
    assert!(why(read(turn).await).contains("over"));
    let (turn, _) = turn_of(of(open().await));
    for _ in 0..7 {
        tokio::time::sleep(Duration::from_secs(4 * 60)).await;
        turn_of(read(turn.clone()).await);
    }
    tokio::time::sleep(Duration::from_secs(3 * 60)).await;
    assert!(closed(), "read without end");
}

/// An asker that hangs up while a site opens leaves nobody with its turn, so
/// it is closed then and not when it has been left alone for long enough.
#[tokio::test]
async fn a_site_opened_for_an_asker_that_hung_up_is_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let script = crate::site::view::tests::Script::default();
    script.signed.store(true, Ordering::SeqCst);
    let store = Store::open(&tmp.path().join("v"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    store
        .enrol_site(crate::enrolled::tests::acme(), None)
        .unwrap();
    let secret = Secret::new(CANARY.as_bytes().to_vec()).unwrap();
    let entry = store.add(password("me@example.org"), secret, 1).unwrap();
    let listed = crate::service::listed_only();
    store.approve(&entry.handle, &listed, 1).unwrap();
    let mut door = Door::at(AT).unwrap();
    door.opener = Some(scripted(&script));
    // SAFETY: getuid cannot fail.
    let me = unsafe { libc::getuid() };
    let service = Service::new(store, me).unwrap().door(Arc::new(door));
    let (mut asker, vault) = tokio::net::UnixStream::pair().unwrap();
    let serving = tokio::spawn(crate::service::connection(Arc::new(service), vault));
    let ask = proto::Request::ReadSite {
        site: "acme".into(),
    };
    let ask = serde_json::to_vec(&ask).unwrap();
    let length = u32::try_from(ask.len()).unwrap().to_be_bytes();
    use tokio::io::AsyncWriteExt;
    asker
        .write_all(&[&length[..], &ask].concat())
        .await
        .unwrap();
    while script.asked.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    drop(asker);
    assert!(serving.await.unwrap().is_err());
    assert!(script.closed.load(Ordering::SeqCst));
}

#[test]
fn only_the_two_request_permissions_accept_the_web_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("v"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    let door = Door::at(AT).unwrap();
    let mut key = device(b"one");
    let shown = Digest::of(b"one");
    let c = Challenge::of(&[0; 32], &shown);
    let enrolled_key = enrolled(&key.enrol(&c), &door.page, &c).unwrap();
    store
        .enrol(Enrolled {
            key: enrolled_key,
            name: "one".into(),
            at: 1,
        })
        .unwrap();
    key.origin = format!("https://{}", door.page.host());
    let answer = |offer: Value, key: &Device| {
        let text = offer["challenge"].as_str().unwrap();
        let challenge = door
            .held()
            .asked
            .iter()
            .find(|a| a.challenge.text() == text)
            .unwrap()
            .challenge;
        Finish {
            challenge: text.into(),
            signed: key.sign(&challenge),
        }
    };
    let handle = Handle::new("acme", Kind::Password).unwrap();
    for act in [
        Act::Open,
        Act::Invite,
        Act::Approve {
            handle: handle.clone(),
            shown,
            definition: None,
        },
        Act::Remove { handle, shown },
        Act::DropSite {
            name: "acme".into(),
            shown,
            password: None,
        },
        Act::View {
            name: "acme".into(),
            shown,
        },
        Act::SignIn {
            name: "acme".into(),
            shown,
            width: 390,
            height: 600,
        },
        Act::Forget { id: "one".into() },
    ] {
        let offer = door.ask(Asking::Act(act), &shown).unwrap();
        let a = answer(offer, &key);
        let asked = door.answered(&a.challenge).unwrap();
        assert!(door
            .signed(&store, &a, &asked)
            .unwrap_err()
            .why
            .contains("another page"));
    }
    let setup =
        serde_json::from_value(acme_with("me@acme.example", (Value::Null, Value::Null))).unwrap();
    let a = answer(door.ask(Asking::Setup(setup, None), &shown).unwrap(), &key);
    assert!(door
        .signed(&store, &a, &door.answered(&a.challenge).unwrap())
        .is_err());
    assert!(enrolled(&key.enrol(&c), &door.page, &c).is_err());
    for p in [Permission::Send, Permission::Allow] {
        let ask = || door.offer(p, shown, "q").unwrap();
        let good = answer(ask(), &key);
        assert_eq!(door.permission(&store, &good, shown), Ok(p));
        assert!(door.permission(&store, &good, shown).is_err());
        let changed = answer(ask(), &key);
        assert!(door
            .permission(&store, &changed, Digest::of(b"changed"))
            .is_err());
        let old = answer(ask(), &key);
        door.withdraw("q");
        assert!(door.permission(&store, &old, shown).is_err());
        let late = answer(ask(), &key);
        door.held().asked.last_mut().unwrap().until = Instant::now();
        assert!(door.permission(&store, &late, shown).is_err());
        key.origin = AT.into();
        assert!(door
            .permission(&store, &answer(ask(), &key), shown)
            .is_err());
        key.origin = format!("https://{}", door.page.host());
    }
}

#[test]
fn site_setup_can_remove_kinds_but_cannot_add_them() {
    let old = r#"{"site":{"name":"acme","start":"https://app.acme.example","path":"/billing","hosts":["app.acme.example"],"assets":[],"account":"me@acme.example"},"was_site":null,"entry":{"handle":"acme/password","username":"me@acme.example","origins":["https://app.acme.example"],"uses":[],"hops":[],"carried":null},"was_entry":null}"#;
    let setup: Setup = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_string(&setup).unwrap(), old);
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("v"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
    let mut site = crate::enrolled::tests::acme();
    for path in ["first", "second"] {
        site.allowed.push(
            crate::site::request::Write::read(
                &json!({"method":"POST","url":format!("https://app.acme.example/{path}")}),
            )
            .unwrap()
            .kind()
            .unwrap(),
        );
    }
    store.enrol_site(site.clone(), None).unwrap();
    let form = acme_with("me@acme.example", (json!(site.digest()), Value::Null));
    let mut setup: Setup = serde_json::from_value(form.clone()).unwrap();
    setup.keep_allowed(&store).unwrap();
    assert_eq!(setup.site.allowed, site.allowed);
    assert!(setup.keep_allowed(&store).is_err());
    let mut setup: Setup = serde_json::from_value(form).unwrap();
    setup.remove_allowed.push(0);
    setup.keep_allowed(&store).unwrap();
    assert_eq!(setup.site.allowed, site.allowed[1..]);
    assert!(setup.says().contains("/second"));
}

struct Reading {
    service: Service,
    door: Arc<Door>,
    key: Device,
    script: crate::site::view::tests::Script,
    turn: String,
    _tmp: tempfile::TempDir,
}

impl Reading {
    async fn begin() -> Self {
        Self::begin_at(crate::enrolled::tests::acme()).await
    }

    async fn begin_at(site: crate::enrolled::Site) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("v"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
        if site.login.is_none() {
            let entry = store
                .add(
                    password("me@acme.example"),
                    Secret::new(CANARY.into()).unwrap(),
                    1,
                )
                .unwrap();
            store
                .approve(&entry.handle, &crate::service::listed_only(), 1)
                .unwrap();
        }
        store.enrol_site(site, None).unwrap();
        let script = crate::site::view::tests::Script::default();
        script.signed.store(true, Ordering::SeqCst);
        let door = Arc::new(Door::at(AT).unwrap().opening(scripted(&script)));
        let mut key = device(b"key");
        let c = Challenge::of(&[1; 32], &Digest::of(b"enrol"));
        store
            .enrol(Enrolled {
                key: enrolled(&key.enrol(&c), &door.page, &c).unwrap(),
                name: "key".into(),
                at: 1,
            })
            .unwrap();
        key.origin = format!("https://{}", door.page.host());
        let service = Service::new(store, OWNER).unwrap().door(door.clone());
        let proto::Response::Read {
            read: crate::reading::Read::Page { turn, .. },
        } = service.read_site("acme").await
        else {
            panic!()
        };
        Self {
            _tmp: tmp,
            service,
            door,
            key,
            script,
            turn,
        }
    }

    async fn act(&self, step: crate::site::Step) -> crate::reading::Read {
        match self.service.read_step(&self.turn, &step).await {
            proto::Response::Read { read } => read,
            other => panic!("{other:?}"),
        }
    }

    fn post(&self, id: &str, search: &str, body: &str) {
        self.script.says.lock().unwrap().push(json!({
            "method":"Fetch.requestPaused","sessionId":"S",
            "params":{"requestId":id,"frameId":"T","request":{
                "method":"POST","url":format!("https://app.acme.example/save?{search}"),
                "headers":{"content-type":"application/json"},"hasPostData":true,
                "postDataEntries":[{"bytes":STANDARD.encode(body)}]
            }}
        }));
    }

    async fn click(&self, id: &str, body: &str) -> crate::reading::Read {
        self.post(id, "item=2", body);
        self.act(crate::site::Step::Click {
            reference: "e1".into(),
        })
        .await
    }

    async fn ask_for(&self, id: &str) -> Value {
        let step = crate::site::Step::Ask { request: id.into() };
        assert_eq!(self.act(step).await, crate::reading::Read::Waiting);
        self.look().await
    }

    async fn look(&self) -> Value {
        let request = proto::Request::Held {
            site: "acme".into(),
        };
        assert!(!self.service.may(OWNER + 1, &request));
        assert!(self.service.may(0, &request) && self.service.may(OWNER, &request));
        match self.service.held("acme", &request).await {
            proto::Response::Held { card } => card,
            other => panic!("{other:?}"),
        }
    }

    fn sign(&self, offer: &Value) -> proto::Request {
        let challenge = offer["challenge"].as_str().unwrap().to_string();
        let c = self
            .door
            .held()
            .asked
            .iter()
            .find(|a| a.challenge.text() == challenge)
            .unwrap()
            .challenge;
        proto::Request::HeldAnswer {
            site: "acme".into(),
            answer: Finish {
                challenge,
                signed: self.key.sign(&c),
            },
        }
    }
}

#[tokio::test(start_paused = true)]
async fn one_pause_one_answer_and_the_owner_never_waits_for_a_poll() {
    use crate::reading::Read;
    use crate::site::Step;
    let r = Reading::begin().await;
    let body = r#"{"what":"keep","n":3}"#;
    let page = r.click("first", body).await;
    assert!(
        matches!(&page,Read::Page{held,..} if held[0].id=="w1"),
        "{page:?}"
    );
    assert!(!format!("{page:?}").contains("item="));
    let shown = r.ask_for("w1").await;
    assert_eq!(shown["body"]["text"], body);
    assert_eq!(shown["address"], "https://app.acme.example/save?item=2");
    assert!(r.script.was_asked("Fetch.continueRequest").is_empty());
    let now = tokio::time::Instant::now();
    assert_eq!(r.act(Step::Wait).await, Read::Waiting);
    assert_eq!(now.elapsed(), Duration::from_secs(50));
    tokio::time::sleep(Duration::from_secs(6 * 60)).await;
    let proof = r.sign(&r.look().await["send"]);
    let owner = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(matches!(
            r.service.held("acme", &proof).await,
            proto::Response::Held { .. }
        ));
    };
    let (answer, ()) = tokio::join!(r.act(Step::Wait), owner);
    assert!(matches!(answer,Read::Decided{message} if message.contains("sent once")));
    assert!(matches!(
        r.service.held("acme", &proof).await,
        proto::Response::Refused { .. }
    ));
    assert_eq!(
        r.script.was_asked("Fetch.continueRequest"),
        [json!({"requestId":"first"})]
    );
    r.click("second", body).await;
    let card = r.ask_for("w2").await;
    let proof = r.sign(&card["send"]);
    r.act(Step::Read).await;
    assert_eq!(
        r.script.was_asked("Fetch.failRequest")[0]["requestId"],
        "second"
    );
    r.click("third", body).await;
    let card = r.ask_for("w3").await;
    assert!(matches!(
        r.service.held("acme", &proof).await,
        proto::Response::Refused { .. }
    ));
    let no = proto::Request::HeldRefuse {
        site: "acme".into(),
        question: card["question"].as_str().unwrap().into(),
    };
    r.service.held("acme", &no).await;
    assert!(
        matches!(r.act(Step::Wait).await,Read::Decided{message} if message.contains("said no"))
    );
    r.click("fourth", body).await;
    assert!(
        matches!(r.act(Step::Ask{request:"w4".into()}).await,Read::Decided{message} if message.contains("already"))
    );
    r.service.read_end(&r.turn).await;
    assert_eq!(r.script.was_asked("Fetch.failRequest").len(), 3);
    assert_eq!(r.script.was_asked("Fetch.continueRequest").len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_site_with_no_password_holds_a_write_too() {
    let mut site = crate::enrolled::tests::acme();
    site.login = Some("me@acme.example".into());
    site.emailed = serde_json::from_value(
        json!({"from":"send@acme.example","wants":{"kind":"code","length":6,"digits":true}}),
    )
    .unwrap();
    let r = Reading::begin_at(site).await;
    let page = r.click("first", "{}").await;
    assert!(
        matches!(&page, crate::reading::Read::Page{held,..} if held.len() == 1),
        "{page:?}"
    );
    r.service
        .held("acme", &r.sign(&r.ask_for("w1").await["send"]))
        .await;
    assert_eq!(r.script.was_asked("Fetch.continueRequest").len(), 1);
    // One left behind when that was set up is looked for all the same.
    r.service.with_store(|store, _, _| {
        let old = Secret::new(CANARY.into()).unwrap();
        store.add(password("me@acme.example"), old, 1).unwrap();
    });
    let body = json!({ "said": CANARY }).to_string();
    let crate::reading::Read::Over { why } = r.click("second", &body).await else {
        panic!("a stored password was let by")
    };
    assert!(why.contains("stored password"), "{why}");
}

#[tokio::test(start_paused = true)]
async fn a_failed_request_can_only_be_allowed_and_a_near_miss_is_stopped() {
    use crate::site::Step;
    let r = Reading::begin().await;
    r.post("first", "item=2", r#"{"name":"same","n":1}"#);
    r.act(Step::Read).await;
    let card = r.ask_for("r1").await;
    assert!(card.get("send").is_none());
    assert!(card["kind"].is_string());
    let yes = r.sign(&card["allow"]);
    assert!(matches!(
        r.service.held("acme", &yes).await,
        proto::Response::Held { .. }
    ));
    assert!(r.script.was_asked("Fetch.continueRequest").is_empty());
    r.post("match", "item=4", r#"{"name":"same","n":2}"#);
    r.post("miss", "item=4", r#"{"name":"different","n":2}"#);
    r.act(Step::Read).await;
    assert_eq!(
        r.script.was_asked("Fetch.continueRequest"),
        [json!({"requestId":"match"})]
    );
    assert_eq!(r.script.was_asked("Fetch.failRequest").len(), 2);
    r.service.read_end(&r.turn).await;
}

#[tokio::test(start_paused = true)]
async fn no_more_than_five_questions_and_a_live_view_ends_the_wait() {
    use crate::reading::Read;
    use crate::site::Step;
    let r = Reading::begin().await;
    for n in 1..=5 {
        r.click(&n.to_string(), "{}").await;
        r.ask_for(&format!("w{n}")).await;
        r.act(Step::Read).await;
    }
    r.click("last", "{}").await;
    assert!(
        matches!(r.act(Step::Ask{request:"w6".into()}).await,Read::Decided{message} if message.contains("five"))
    );
    r.service.read_end(&r.turn).await;
    let r = Reading::begin().await;
    r.click("first", "{}").await;
    r.ask_for("w1").await;
    let (answer, ()) = tokio::join!(r.act(Step::Wait), r.service.signings.give_way("acme"));
    assert!(matches!(answer, Read::Over { .. }));
    assert!(r.script.closed.load(Ordering::SeqCst));
    assert!(r.door.held().asked.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_site_changed_while_it_is_read_is_not_called_a_shown_password() {
    use crate::reading::Read;
    for removed in [true, false] {
        let r = Reading::begin().await;
        r.service.with_store(|store, _, _| {
            let mut site = store.sites().unwrap().pop().unwrap();
            let shown = site.digest();
            if removed {
                store.drop_site(&site.name, &shown).unwrap();
            } else {
                site.path = "/elsewhere".into();
                store.enrol_site(site, Some(&shown)).unwrap();
            }
        });
        let Read::Over { why } = r.click("first", "{}").await else {
            panic!("a changed site was read on")
        };
        assert!(why.contains("changed or removed"), "{why}");
        assert!(r.script.was_asked("Fetch.continueRequest").is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn neither_a_body_nor_a_search_can_show_the_password() {
    use crate::site::Step;
    for (search, body) in [
        ("n=3", json!(CANARY).to_string()),
        ("n=3", json!(CANARY).to_string().replace('c', r"\u0063")),
        ("q=%63anary-7d21c0de55aa", "{}".into()),
        ("bad=%ff&q=%63anary-7d21c0de55aa", "{}".into()),
        ("n=4", r#"{"q":"%63anary-7d21c0de55aa"}"#.into()),
    ] {
        let r = Reading::begin().await;
        r.post("secret", search, &body);
        let page = r
            .act(Step::Click {
                reference: "e1".into(),
            })
            .await;
        assert!(matches!(page, crate::reading::Read::Over { .. }));
        assert!(!format!("{page:?}").contains(CANARY));
        assert!(r.script.was_asked("Fetch.continueRequest").is_empty());
        assert_eq!(r.script.was_asked("Fetch.failRequest").len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_question_expires_and_cannot_outlive_the_reading() {
    use crate::reading::Read;
    use crate::site::Step;
    let r = Reading::begin().await;
    r.click("first", "{}").await;
    r.ask_for("w1").await;
    tokio::time::sleep(Duration::from_secs(901)).await;
    assert!(
        matches!(r.act(Step::Wait).await,Read::Decided{message} if message.contains("time ran out"))
    );
    assert_eq!(r.script.was_asked("Fetch.failRequest").len(), 1);
    r.click("second", "{}").await;
    r.ask_for("w2").await;
    tokio::time::sleep(Duration::from_secs(901)).await;
    assert!(r.script.closed.load(Ordering::SeqCst));
    assert!(r.script.was_asked("Fetch.continueRequest").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_kind_sends_the_pause_only_on_the_site_that_was_shown() {
    let r = Reading::begin().await;
    r.click("first", r#"{"n":1}"#).await;
    let card = r.ask_for("w1").await;
    let allow = r.sign(&card["allow"]);
    assert!(matches!(
        r.service.held("acme", &allow).await,
        proto::Response::Held { .. }
    ));
    r.click("same", r#"{"n":2}"#).await;
    r.click("other", r#"{"x":1}"#).await;
    let card = r.ask_for("w2").await;
    let allow = r.sign(&card["allow"]);
    r.service.with_store(|store, _, _| {
        let mut site = store.sites().unwrap().pop().unwrap();
        assert_eq!(site.allowed.len(), 1);
        let shown = site.digest();
        site.allowed.clear();
        store.enrol_site(site, Some(&shown)).unwrap();
    });
    assert!(matches!(
        r.service.held("acme", &allow).await,
        proto::Response::Refused { .. }
    ));
    r.service.read_end(&r.turn).await;
    assert_eq!(
        r.script.was_asked("Fetch.continueRequest"),
        [json!({"requestId":"first"}), json!({"requestId":"same"})]
    );
    assert_eq!(
        r.script.was_asked("Fetch.failRequest")[0]["requestId"],
        "other"
    );
}
