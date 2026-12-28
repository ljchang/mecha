//! The owner's hands on a site's browser (docs/VAULT-DESIGN.md §6, rung 4):
//! a picture going out, a pointer and keys coming back, for a sign-in only
//! a person can do. Who may look is `page.rs`'s; what the browser may do
//! meanwhile is here.
//!
//! - *The host list stays on.* The proxy refuses any other host, and a page
//!   is opened only on the site's own: one of its asset hosts is fetched
//!   from and never shown.
//! - *Nothing is downloaded and nothing uploaded*, by the browser's own
//!   switches, set on a tab before it loads anything.
//! - *A picture is held in memory* and written nowhere, and so is what the
//!   owner types.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;

use super::cdp::{Cdp, Event};
use super::reads::{Reads, Refused};
use super::Browser;
use crate::enrolled::Site;
use crate::HostPattern;

/// How long the page has to answer one thing asked of it.
const ANSWER: Duration = Duration::from_secs(10);
/// How long the start page has to show the account, once asked for.
const SHOWS: Duration = Duration::from_secs(10);
/// The most tabs a site may open before the next is closed instead.
const TABS: usize = 8;
/// The most typed at once.
const MAX_TEXT: usize = 2000;

type Opens = Arc<dyn Fn(&reqwest::Url) -> bool + Send + Sync>;

/// What a view needs to know of its site.
#[derive(Clone)]
pub struct Place {
    start: String,
    account: String,
    opens: Opens,
    /// In a private window, of which nothing is kept.
    private: bool,
    /// A reading sends only reads and requests the owner signed for.
    reads: bool,
    pub(crate) check: Option<super::reads::Check>,
}

/// The hosts a look at a site came by: those a page was opened on, and
/// every one that was asked for.
#[derive(Debug, Default)]
pub struct Seen {
    pub pages: BTreeSet<String>,
    pub asked: BTreeSet<String>,
}

/// What a site's browser may reach.
#[derive(Clone)]
pub enum Reach {
    Only(Vec<HostPattern>),
    /// Any public host, each written down. Only for a browser that holds
    /// nothing (`find.rs`).
    Public(Arc<Mutex<Seen>>),
}

/// Whose profile a look at an address is given: no site's, and it keeps
/// nothing (`Place::private`).
pub(crate) const LOOKING: &str = "looking-";
/// The most hosts written down of one look.
const MOST_SEEN: usize = 200;

/// One opening of a site's browser: whose profile, what it may reach, and
/// where it starts.
#[derive(Clone)]
pub struct Visit {
    pub id: String,
    pub reach: Reach,
    pub place: Place,
}

impl Visit {
    pub fn of(site: &Site) -> Visit {
        Visit {
            id: site.name.clone(),
            reach: Reach::Only(site.reaches()),
            place: Place::of(site),
        }
    }

    /// The site opened to be read: `reads.rs` holds what it sends.
    pub fn reading(site: &Site) -> Visit {
        let mut visit = Visit::of(site);
        visit.place.reads = true;
        visit
    }

    /// A look at an address the owner typed, with nothing of the owner's.
    pub(crate) fn looking(start: &str) -> (Visit, Arc<Mutex<Seen>>) {
        let seen: Arc<Mutex<Seen>> = Arc::default();
        let pages = seen.clone();
        let place = Place {
            start: start.to_string(),
            account: String::new(),
            private: true,
            reads: false,
            check: None,
            opens: Arc::new(move |url| {
                let host = url.host_str().filter(|_| url.scheme() == "https");
                if let Some(host) = host {
                    let mut seen = pages.lock().unwrap_or_else(|e| e.into_inner());
                    if seen.pages.len() < MOST_SEEN {
                        seen.pages.insert(host.to_string());
                    }
                }
                host.is_some()
            }),
        };
        let visit = Visit {
            // No site has it: a site's name does not end in a dash.
            id: LOOKING.into(),
            reach: Reach::Public(seen.clone()),
            place,
        };
        (visit, seen)
    }
}

impl Reach {
    pub(super) fn policy(self) -> super::proxy::Policy {
        match self {
            Reach::Only(hosts) => {
                super::proxy::Policy::only(move |host| hosts.iter().any(|h| h.matches(host)))
            }
            Reach::Public(seen) => super::proxy::Policy::only(move |host| {
                let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
                if seen.asked.len() < MOST_SEEN {
                    seen.asked.insert(host.to_string());
                }
                true
            }),
        }
    }
}

impl Place {
    pub fn of(site: &Site) -> Place {
        let own = site.clone();
        Place {
            start: format!("{}{}", site.start, site.path),
            account: site.account.clone(),
            private: false,
            reads: false,
            check: None,
            opens: Arc::new(move |url| {
                url.scheme() == "https" && url.host_str().is_some_and(|host| own.may_open(host))
            }),
        }
    }

    /// A site a test serves on this machine, where there is no https.
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn served(start: &str, account: &str) -> Place {
        let own = reqwest::Url::parse(start).unwrap();
        Place {
            start: start.to_string(),
            account: account.to_string(),
            private: false,
            reads: false,
            check: None,
            opens: Arc::new(move |url| url.origin() == own.origin()),
        }
    }

    #[cfg(all(
        test,
        any(
            all(target_os = "macos", feature = "macos-vm-tests"),
            all(target_os = "linux", feature = "linux-site-tests")
        )
    ))]
    pub(crate) fn in_private(mut self) -> Place {
        self.private = true;
        self
    }

    /// The same, opened to be read.
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn opened(mut self, reads: bool) -> Place {
        self.reads = reads;
        self
    }

    /// Whether `address` is the very page the site starts at. Only there
    /// does the account's name mean being signed in: a sign-in in two
    /// steps names it on the page that is still asking for the code.
    fn starts(&self, address: &str) -> bool {
        match (
            reqwest::Url::parse(address),
            reqwest::Url::parse(&self.start),
        ) {
            (Ok(a), Ok(start)) => a.origin() == start.origin() && a.path() == start.path(),
            _ => false,
        }
    }

    /// Whether a page at `address` may be shown, or acted on.
    fn shows(&self, address: &str) -> bool {
        address == "about:blank" || reqwest::Url::parse(address).is_ok_and(|url| (self.opens)(&url))
    }
}

/// One thing the owner's hand does. `x` and `y` are fractions of the picture.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Hand {
    Click { x: f64, y: f64 },
    Scroll { x: f64, y: f64, dy: f64 },
    Key { key: String },
    Back,
}

/// What the page looks like now.
pub struct Look {
    pub address: String,
    /// A JPEG. None when the page is not one of the site's own.
    pub picture: Option<Vec<u8>>,
    /// The page the site starts at shows the enrolled account.
    pub signed_in: bool,
}

/// How long a step waits for the page of a tab it opened.
const OPENING: Duration = Duration::from_secs(5);

struct Tab {
    target: String,
    session: String,
    size: Option<(u32, u32)>,
    /// One of the site's, and not the blank one Chrome starts with.
    opened: bool,
    /// Its rules are in place. It is not shown or driven before.
    ruled: bool,
    /// The last page it asked for did not come.
    dropped: bool,
}

type Tabs = Arc<Mutex<Vec<Tab>>>;

fn held(tabs: &Tabs) -> std::sync::MutexGuard<'_, Vec<Tab>> {
    tabs.lock().unwrap_or_else(|e| e.into_inner())
}

/// `host` as a name or an address is written, and None for anything else.
fn plain(host: &str) -> Option<String> {
    // It is spelled as the page asked for it, a last dot included. A pattern
    // is not a host, and the owner may copy what is told into the list.
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let address = bare.parse::<std::net::IpAddr>().is_ok();
    let named = host == "localhost" || (!host.contains('*') && HostPattern::parse(&host).is_ok());
    (address || named).then(|| bare.to_string())
}

/// Hosts a site asked for that are not on its list, for as long as it is
/// open: the proxy tells each once, and who was told may not have heard.
#[derive(Default)]
pub(super) struct Unlisted(Mutex<BTreeSet<String>>);

impl Unlisted {
    /// Takes in what is new, and gives all there is.
    pub(super) fn with(&self, new: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for host in new.into_iter().filter_map(|h| plain(&h)) {
            if all.len() < MOST_SEEN {
                all.insert(host);
            }
        }
        all.iter().cloned().collect()
    }
}

pub struct View {
    pub(crate) cdp: Arc<Cdp>,
    place: Place,
    tabs: Tabs,
    guard: tokio::task::JoinHandle<()>,
    /// Taken when the view ends. None in a test with no browser.
    browser: Mutex<Option<Browser>>,
    signing: Mutex<super::signin::State>,
    unlisted: Unlisted,
    /// The rule of a view opened to read.
    pub(crate) reads: Option<Arc<Reads>>,
    page: tokio::sync::Mutex<super::drive::Driven>,
    /// How long a test's browser takes to close, and that it has.
    #[cfg(test)]
    closing: Option<(Duration, Arc<std::sync::atomic::AtomicBool>)>,
}

impl View {
    pub async fn of(browser: Browser, place: Place) -> Result<View> {
        let mut view = Self::over(browser.cdp.clone(), place).await?;
        view.browser = Mutex::new(Some(browser));
        Ok(view)
    }

    /// Watches every tab from before it loads anything, then opens the
    /// site's start page in one.
    pub(crate) async fn over(cdp: Arc<Cdp>, place: Place) -> Result<View> {
        let tabs: Tabs = Arc::default();
        let events = cdp.events();
        let reads = place
            .reads
            .then(|| Arc::new(Reads::checking(place.check.clone())));
        let guard = tokio::spawn(watch(
            cdp.clone(),
            events,
            place.clone(),
            tabs.clone(),
            reads.clone(),
        ));
        let view = View {
            cdp,
            place,
            tabs,
            guard,
            browser: Mutex::new(None),
            signing: Mutex::default(),
            unlisted: Default::default(),
            reads,
            page: Default::default(),
            #[cfg(test)]
            closing: None,
        };
        let mut window = json!({});
        if view.place.private {
            let made = view
                .cdp
                .call(None, "Target.createBrowserContext", json!({}));
            let id = made.await?["browserContextId"].clone();
            if !id.is_string() {
                bail!("the browser opened no private window");
            }
            window["browserContextId"] = id;
        }
        let within = |mut params: Value| {
            if let Some(id) = window.get("browserContextId") {
                params["browserContextId"] = id.clone();
            }
            params
        };
        let deny = within(json!({"behavior": "deny"}));
        view.cdp
            .call(None, "Browser.setDownloadBehavior", deny)
            .await?;
        view.cdp
            .call(
                None,
                "Target.setAutoAttach",
                json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
            )
            .await?;
        let made = view
            .cdp
            .call(
                None,
                "Target.createTarget",
                within(json!({"url": "about:blank"})),
            )
            .await?;
        let target = made["targetId"].as_str().context("no tab was made")?;
        let session = tokio::time::timeout(ANSWER, async {
            loop {
                let found = held(&view.tabs)
                    .iter()
                    .find(|t| t.target == target && t.ruled)
                    .map(|t| t.session.clone());
                match found {
                    Some(session) => return session,
                    None => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        })
        .await
        .context("the site's tab could not be watched")?;
        if let Some(tab) = held(&view.tabs).iter_mut().find(|t| t.session == session) {
            tab.opened = true;
        }
        view.go_to_start(&session).await?;
        Ok(view)
    }

    /// What a view opened to read has refused to send. An error once its
    /// rule can no longer be held, or if it has none.
    pub fn refused(&self) -> Result<Vec<Refused>> {
        let reads = self.reads.as_ref();
        let reads = reads.context("this view was not opened to read")?;
        reads.whole()?;
        Ok(reads.refused())
    }

    pub(super) fn page(&self) -> &tokio::sync::Mutex<super::drive::Driven> {
        &self.page
    }

    /// The tab of `session`, to be read and acted on.
    pub(super) async fn page_of(&self, session: String) -> Result<super::page::Page> {
        let target = held(&self.tabs)
            .iter()
            .find(|t| t.session == session)
            .map(|t| t.target.clone())
            .context("the site closed its page")?;
        super::page::Page::over(self.cdp.clone(), session, target).await
    }

    /// Whether a page may be opened at `address`: only the site's own.
    pub(super) fn may_open(&self, address: &str) -> bool {
        address != "about:blank" && self.place.shows(address)
    }

    pub(super) fn signing(&self) -> std::sync::MutexGuard<'_, super::signin::State> {
        self.signing.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn go_to_start(&self, session: &str) -> Result<()> {
        self.ask(session, "Page.navigate", json!({"url": self.place.start}))
            .await
            .map(drop)
    }

    pub(super) async fn ask(&self, session: &str, method: &str, params: Value) -> Result<Value> {
        let asking = async {
            loop {
                match self.cdp.call(Some(session), method, params.clone()).await {
                    // Chrome is putting one page in place of another. What
                    // it refuses with this it did not do, so asking again
                    // does nothing twice.
                    Err(e) if e.to_string().contains("Not attached to an active page") => {
                        tokio::time::sleep(Duration::from_millis(50)).await
                    }
                    answer => return answer,
                }
            }
        };
        tokio::time::timeout(ANSWER, asking)
            .await
            .context("the page did not answer in time")?
    }

    /// The tab on top: the newest, as a pop-up is.
    pub(super) fn top(&self) -> Result<String> {
        held(&self.tabs)
            .iter()
            .rfind(|t| t.ruled)
            .map(|t| t.session.clone())
            .context("the site closed its page")
    }

    async fn history(&self, session: &str) -> Result<(Vec<Value>, usize)> {
        let history = self
            .ask(session, "Page.getNavigationHistory", json!({}))
            .await?;
        let entries = history["entries"].as_array().cloned().unwrap_or_default();
        Ok((
            entries,
            history["currentIndex"].as_u64().unwrap_or(0) as usize,
        ))
    }

    async fn address(&self, session: &str) -> Result<String> {
        let (entries, at) = self.history(session).await?;
        let url = entries.get(at).and_then(|e| e["url"].as_str());
        Ok(url.unwrap_or_default().to_string())
    }

    /// What the site has asked for in this view that its list does not name.
    /// A name or an address and nothing else, since a page chooses what it
    /// asks for.
    pub fn unlisted(&self) -> Vec<String> {
        let browser = self.browser.lock().unwrap_or_else(|e| e.into_inner());
        self.unlisted
            .with(browser.iter().flat_map(|b| b.unlisted()))
    }

    /// The page as it is now, laid out for a screen of `size`. The picture
    /// has `DOTS` dots to each of the page's own.
    pub async fn look(&self, size: (u32, u32)) -> Result<Look> {
        let session = self.top()?;
        let size = (size.0.clamp(320, 1440), size.1.clamp(400, 900));
        let laid_out = held(&self.tabs)
            .iter()
            .any(|t| t.session == session && t.size == Some(size));
        if !laid_out {
            self.ask(
                &session,
                "Emulation.setDeviceMetricsOverride",
                // No scale of its own: that reaches the page and not a frame
                // of another site's, which is then drawn at half its size
                // and clicked in the wrong place. `DOTS` is the browser's.
                json!({"width": size.0, "height": size.1, "deviceScaleFactor": 0, "mobile": false}),
            )
            .await?;
            if let Some(tab) = held(&self.tabs).iter_mut().find(|t| t.session == session) {
                tab.size = Some(size);
            }
        }
        let address = self.address(&session).await?;
        if !self.place.shows(&address) {
            return Ok(Look {
                address,
                picture: None,
                signed_in: false,
            });
        }
        let shot = self
            .ask(
                &session,
                "Page.captureScreenshot",
                json!({"format": "jpeg", "quality": 70}),
            )
            .await?;
        let data = shot["data"].as_str().context("the picture is empty")?;
        let picture = base64::engine::general_purpose::STANDARD.decode(data)?;
        let signed_in = self.place.starts(&address) && self.names_the_account(&session).await?;
        Ok(Look {
            address,
            picture: Some(picture),
            signed_in,
        })
    }

    /// Whether the page shows the account and asks for no password. The
    /// site can say what it likes here: it is asked whose account this is,
    /// and it is the one that knows.
    async fn names_the_account(&self, session: &str) -> Result<bool> {
        let account = serde_json::to_string(&self.place.account.to_lowercase())?;
        let asks = super::signin::ASKS;
        // Whole: an address that ends in the owner's is someone else's.
        let asks = format!(
            r"(() => {{ const b = document.body; if (!b || {asks}) return false;
             const t = b.innerText.toLowerCase(), a = {account};
             for (let i = t.indexOf(a); i >= 0; i = t.indexOf(a, i + 1)) {{
               const before = t.slice(Math.max(0, i - 2), i), after = t.slice(i + a.length);
               if (!/[\p{{L}}\p{{N}}._%+-]$/u.test(before)
                 && !/^[.-]?[\p{{L}}\p{{N}}_%+]/u.test(after)) return true;
             }}
             return false; }})()"
        );
        let said = self
            .ask(session, "Runtime.evaluate", json!({"expression": asks}))
            .await?;
        Ok(said["result"]["value"] == json!(true)
            && !self.a_frame_asks_for_a_password(session).await?)
    }

    /// Whether the page on top is the start page and shows the account.
    pub async fn signed_in(&self) -> Result<bool> {
        let session = self.top()?;
        let address = self.address(&session).await?;
        Ok(self.place.starts(&address) && self.names_the_account(&session).await?)
    }

    /// Goes to where the site starts. None is signed in, by the rule a look
    /// has; otherwise it is the address that was reached instead.
    pub async fn check(&self) -> Result<Option<String>> {
        let session = self.top()?;
        self.go_to_start(&session).await?;
        let until = tokio::time::Instant::now() + SHOWS;
        loop {
            let address = self.address(&session).await?;
            if self.place.starts(&address)
                && self.names_the_account(&session).await.unwrap_or(false)
            {
                return Ok(None);
            }
            if tokio::time::Instant::now() >= until {
                return Ok(Some(address));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Types into the page. The caller wipes its copy; the ones made on the
    /// way to the browser, which has to have it, are not wiped.
    pub async fn type_text(&self, text: &str) -> Result<()> {
        let session = self.driven().await?;
        if text.chars().count() > MAX_TEXT {
            bail!("that is too much to type at once");
        }
        self.ask(&session, "Input.insertText", json!({"text": text}))
            .await
            .map(drop)
    }

    /// The tab on top, if it is one of the site's own pages.
    pub(super) async fn driven(&self) -> Result<String> {
        let session = self.top()?;
        if !self.place.shows(&self.address(&session).await?) {
            bail!("this page is not one of the site's own");
        }
        Ok(session)
    }

    pub async fn act(&self, hand: &Hand) -> Result<()> {
        if let Hand::Back = hand {
            return self.back().await;
        }
        let session = self.driven().await?;
        match hand {
            Hand::Click { x, y } => {
                let (x, y) = self.point(&session, *x, *y).await?;
                for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
                    self.ask(
                        &session,
                        "Input.dispatchMouseEvent",
                        json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1}),
                    )
                    .await?;
                }
            }
            Hand::Scroll { x, y, dy } => {
                let (x, y) = self.point(&session, *x, *y).await?;
                let dy = dy.clamp(-2000.0, 2000.0);
                self.ask(
                    &session,
                    "Input.dispatchMouseEvent",
                    json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": dy}),
                )
                .await?;
            }
            Hand::Key { key } => {
                let number = match key.as_str() {
                    "Enter" => 13,
                    "Tab" => 9,
                    "Backspace" => 8,
                    "Escape" => 27,
                    "End" => 35,
                    "Home" => 36,
                    "ArrowLeft" => 37,
                    "ArrowUp" => 38,
                    "ArrowRight" => 39,
                    "ArrowDown" => 40,
                    "Delete" => 46,
                    // Everything in the field: what is typed next replaces it.
                    "SelectAll" => 65,
                    _ => bail!("not a key this view sends"),
                };
                let text = if key == "Enter" { "\r" } else { "" };
                let (key, code, commands) = match key.as_str() {
                    "SelectAll" => ("a", "KeyA", vec!["selectAll"]),
                    key => (key, key, vec![]),
                };
                for (kind, text) in [("keyDown", text), ("keyUp", "")] {
                    self.ask(
                        &session,
                        "Input.dispatchKeyEvent",
                        json!({
                            "type": kind, "key": key, "code": code,
                            "windowsVirtualKeyCode": number, "text": text, "commands": commands,
                        }),
                    )
                    .await?;
                }
            }
            Hand::Back => {}
        }
        Ok(())
    }

    /// Back a page, or out of a pop-up that has none before it.
    async fn back(&self) -> Result<()> {
        let session = self.top()?;
        let (entries, at) = self.history(&session).await?;
        // The first is the blank page a tab was made with.
        let before = at.checked_sub(1).and_then(|b| entries.get(b));
        if let Some(before) = before.filter(|b| b["url"] != "about:blank") {
            return self
                .ask(
                    &session,
                    "Page.navigateToHistoryEntry",
                    json!({"entryId": before["id"]}),
                )
                .await
                .map(drop);
        }
        if !self.leave(&session).await? {
            bail!("there is no page to go back to");
        }
        Ok(())
    }

    /// Closes the tab of `session` if there is one of the site's under it.
    async fn leave(&self, session: &str) -> Result<bool> {
        let target = {
            let tabs = held(&self.tabs);
            let under = tabs
                .iter()
                .any(|t| t.ruled && t.opened && t.session != session);
            let top = tabs.iter().find(|t| t.session == session);
            top.filter(|_| under).map(|t| t.target.clone())
        };
        let Some(target) = target else {
            return Ok(false);
        };
        self.cdp
            .call(None, "Target.closeTarget", json!({"targetId": target}))
            .await?;
        // Its going is said by an event too; what is under it is on top now.
        held(&self.tabs).retain(|t| t.session != session);
        Ok(true)
    }

    /// The pages of these tabs were dropped by us.
    pub(super) fn dropped(&self, sessions: &[String]) {
        for tab in held(&self.tabs).iter_mut() {
            tab.dropped |= sessions.contains(&tab.session);
        }
    }

    /// Closes a tab on top whose first page was dropped. It is blank, and
    /// hides the page it was opened from.
    pub(super) async fn leave_a_blank(&self) -> Result<()> {
        let blank = held(&self.tabs)
            .last()
            .filter(|t| t.dropped)
            .map(|t| t.session.clone());
        if let Some(session) = blank {
            if matches!(&*self.address(&session).await?, "" | "about:blank") {
                self.leave(&session).await?;
            }
        }
        Ok(())
    }

    /// Waits, for a while, for a tab that was just opened: until its page is
    /// there, or was dropped. `before` is how many there were.
    pub(super) async fn opening(&self, before: usize) {
        let there = async {
            loop {
                let newest = {
                    let tabs = held(&self.tabs);
                    match tabs.last().filter(|_| tabs.len() > before) {
                        None => return,
                        Some(tab) if tab.dropped => return,
                        Some(tab) => tab.ruled.then(|| tab.session.clone()),
                    }
                };
                if let Some(session) = newest {
                    let address = self.address(&session).await.unwrap_or_default();
                    let state = json!({"expression": "document.readyState"});
                    if self.may_open(&address)
                        && self
                            .ask(&session, "Runtime.evaluate", state)
                            .await
                            .is_ok_and(|s| s["result"]["value"] == "complete")
                    {
                        return;
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let _ = tokio::time::timeout(OPENING, there).await;
    }

    pub(super) fn tabs(&self) -> usize {
        held(&self.tabs).len()
    }

    async fn point(&self, session: &str, x: f64, y: f64) -> Result<(f64, f64)> {
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            bail!("that is not on the page");
        }
        let metrics = self
            .ask(session, "Page.getLayoutMetrics", json!({}))
            .await?;
        let size = |name: &str| {
            metrics["cssVisualViewport"][name]
                .as_f64()
                .context("the page did not say its size")
        };
        Ok((x * size("clientWidth")?, y * size("clientHeight")?))
    }

    /// Closes the browser and waits for its profile, which is where being
    /// signed in is kept.
    pub async fn end(&self) -> Result<()> {
        let browser = self
            .browser
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(reads) = &self.reads {
            if let Some(browser) = &browser {
                browser.proxy.shut();
            }
            let _ = tokio::time::timeout(ANSWER, reads.clear(&self.cdp)).await;
        }
        let ended = match browser {
            Some(browser) => {
                // Closing lets go of the service worker that was kept from
                // running, and it writes. So the way out is shut first.
                browser.end().await
            }
            None => Ok(()),
        };
        #[cfg(test)]
        if let Some((takes, closed)) = &self.closing {
            tokio::time::sleep(*takes).await;
            closed.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.guard.abort();
        ended
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.guard.abort();
    }
}

/// Holds every tab to the rules. A tab waits for this before it runs, and
/// a page's request waits for its answer, so what this misses stays shut.
async fn watch(
    cdp: Arc<Cdp>,
    mut events: tokio::sync::broadcast::Receiver<Event>,
    place: Place,
    tabs: Tabs,
    reads: Option<Arc<Reads>>,
) {
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(RecvError::Lagged(_)) => {
                if let Some(reads) = &reads {
                    reads.missed();
                }
                continue;
            }
            Err(RecvError::Closed) => return,
        };
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        match event.method.as_str() {
            "Target.attachedToTarget" => {
                let session = text(&event.params["sessionId"]);
                let info = &event.params["targetInfo"];
                let (target, kind) = (text(&info["targetId"]), text(&info["type"]));
                let (cdp, tabs, reads) = (cdp.clone(), tabs.clone(), reads.clone());
                // Not awaited here: the answers come with the events.
                tokio::spawn(async move {
                    let ready = match (kind == "page", &reads) {
                        (true, reads) => {
                            let reads = reads.as_deref();
                            hold(&cdp, &session, &target, &tabs, reads).await
                        }
                        (false, Some(reads)) => reads.hold(&cdp, &session, &kind).await,
                        (false, None) => Ok(Some(vec![])),
                    };
                    let ready = match ready {
                        // Left waiting, which is not running.
                        Ok(None) => return,
                        // It answers no more while its page is held, which
                        // is for as long as the owner takes. So a tab that is
                        // still there is asked again, and once more after.
                        // Each call may be made twice.
                        Ok(Some(rest)) => {
                            let mut again = true;
                            loop {
                                let done = run(&cdp, &session, &rest).await;
                                let there = held(&tabs).iter().any(|t| t.session == session);
                                if done.is_ok() || !there || !again {
                                    break done;
                                }
                                again = reads.as_ref().is_some_and(|r| r.holds(&session));
                                tokio::time::sleep(Duration::from_millis(250)).await;
                            }
                        }
                        Err(e) => Err(e),
                    };
                    match ready {
                        Ok(()) => {
                            if let Some(tab) = held(&tabs).iter_mut().find(|t| t.session == session)
                            {
                                tab.ruled = true;
                            }
                        }
                        Err(_) => {
                            held(&tabs).retain(|t| t.session != session);
                            let _ = cdp
                                .call(None, "Target.closeTarget", json!({"targetId": target}))
                                .await;
                        }
                    }
                });
            }
            "Target.detachedFromTarget" => {
                let session = text(&event.params["sessionId"]);
                held(&tabs).retain(|t| t.session != session);
                if let Some(reads) = &reads {
                    reads.gone(&session);
                }
            }
            "Fetch.requestPaused" => {
                let Some(session) = event.session.clone() else {
                    continue;
                };
                // A tab's main frame has the tab's own id.
                let frame = text(&event.params["frameId"]);
                let of = held(&tabs)
                    .iter()
                    .find(|t| t.session == session)
                    .map(|t| t.target.clone());
                // One from a tab or a frame not known is not guessed to be a
                // frame's: it is held to the same rule as a main page.
                let framed = of.is_some_and(|target| !frame.is_empty() && target != frame);
                let framed = framed || reads.as_ref().is_some_and(|r| r.is_frame(&session));
                let address = text(&event.params["request"]["url"]);
                let own = address != "about:blank" && place.shows(&address);
                let may = framed || own || address == "about:blank";
                let id = event.params["requestId"].clone();
                let cdp = cdp.clone();
                if let Some(reads) = reads.clone() {
                    let decision = reads.decide(&event, own);
                    // A failure leaves it paused, which is stopped.
                    tokio::spawn(async move {
                        let _ = reads.answer(&cdp, &event, framed, own, decision).await;
                    });
                    continue;
                }
                tokio::spawn(async move {
                    let (method, params) = match may {
                        true => ("Fetch.continueRequest", json!({"requestId": id})),
                        false => (
                            "Fetch.failRequest",
                            // Given up and not failed: the page there was stays.
                            json!({"requestId": id, "errorReason": "Aborted"}),
                        ),
                    };
                    let _ = cdp.call(Some(&session), method, params).await;
                });
            }
            // Whether a tab's page came. What a page fetches is not one.
            "Network.requestWillBeSent" | "Network.loadingFailed"
                if event.params["type"] == "Document" =>
            {
                let session = event.session.as_deref();
                let mut tabs = held(&tabs);
                if let Some(tab) = tabs.iter_mut().find(|t| Some(&*t.session) == session) {
                    tab.dropped = event.method == "Network.loadingFailed";
                }
            }
            _ => {
                // Nobody is there to press a page's box, and the first can come
                // before the page is ever read.
                let answer = super::page::answer_to(&event).filter(|_| reads.is_some());
                if let (Some(answer), Some(session)) = (answer, event.session.clone()) {
                    let cdp = cdp.clone();
                    tokio::spawn(async move {
                        let method = "Page.handleJavaScriptDialog";
                        let _ = cdp.call(Some(&session), method, answer).await;
                    });
                }
            }
        }
    }
}

/// Makes the calls that are left and then lets it run. A tab opened by another
/// page answers some of them only once it runs, so they are sent in order and
/// waited for together: Chrome takes them in that order, so each is in place
/// before the page is. What may leave is held before any of this.
async fn run(cdp: &Cdp, session: &str, rest: &[super::reads::Asked]) -> Result<()> {
    let on = Some(session);
    let mut calls = futures::stream::FuturesOrdered::new();
    for (method, params) in rest {
        calls.push_back(cdp.call(on, method, params.clone()));
    }
    let last = cdp.call(on, "Runtime.runIfWaitingForDebugger", json!({}));
    calls.push_back(last);
    let mut answers: Vec<Result<Value>> = futures::StreamExt::collect(calls).await;
    // One that ended meanwhile does not say that it ran.
    answers.pop();
    answers.into_iter().try_for_each(|a| a.map(drop))
}

/// Puts a tab under the rules, before it runs. Gives what is left to ask.
async fn hold(
    cdp: &Cdp,
    session: &str,
    target: &str,
    tabs: &Tabs,
    reads: Option<&Reads>,
) -> Result<Option<Vec<super::reads::Asked>>> {
    {
        let mut tabs = held(tabs);
        if tabs.len() >= TABS {
            bail!("the site has opened too many pages");
        }
        // Known first: the rule for its main frame needs its id.
        tabs.push(Tab {
            target: target.to_string(),
            session: session.to_string(),
            size: None,
            opened: false,
            ruled: false,
            dropped: false,
        });
    }
    let on = Some(session);
    let mut rest = match reads {
        Some(reads) => reads.hold(cdp, session, "page").await?.unwrap_or_default(),
        None => {
            let documents = json!({"patterns": [{"urlPattern": "*", "resourceType": "Document"}]});
            cdp.call(on, "Fetch.enable", documents).await?;
            vec![]
        }
    };
    rest.push(("Page.enable", json!({})));
    // A chooser that is intercepted never opens, and nothing answers it.
    rest.push((
        "Page.setInterceptFileChooserDialog",
        json!({"enabled": true}),
    ));
    Ok(Some(rest))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// A browser that is a script: one tab, on the site's start page, which
    /// shows the account once `signed` says so.
    #[derive(Default, Clone)]
    pub(crate) struct Script {
        pub(crate) signed: Arc<AtomicBool>,
        /// What was asked of it, with its parameters.
        pub(crate) asked: Arc<Mutex<Vec<(String, Value)>>>,
        /// Where its tab is, when not at the start page.
        pub(crate) at: Arc<Mutex<Option<String>>>,
        /// What is found on its page to fill in, when that is asked.
        pub(crate) page: Arc<Mutex<Option<Value>>>,
        /// What its page says, when it is read.
        pub(crate) words: Arc<Mutex<String>>,
        /// It never answers when its page is read.
        pub(crate) hangs: Arc<AtomicBool>,
        /// What it says unasked, after its next answer.
        pub(crate) says: Arc<Mutex<Vec<Value>>>,
        /// How long it takes to close.
        pub(crate) closes_in: Duration,
        /// It has closed by itself.
        pub(crate) closed: Arc<AtomicBool>,
    }

    impl Script {
        pub(crate) fn was_asked(&self, method: &str) -> Vec<Value> {
            let asked = self.asked.lock().unwrap();
            let of = asked.iter().filter(|(m, _)| m == method);
            of.map(|(_, params)| params.clone()).collect()
        }

        pub(crate) async fn view(&self, place: Place) -> Result<View> {
            let (ours, theirs) = tokio::io::duplex(1 << 20);
            let (from, to) = tokio::io::split(ours);
            let (script, start) = (self.clone(), place.start.clone());
            tokio::spawn(async move {
                let (from, mut to) = tokio::io::split(theirs);
                let mut from = BufReader::new(from);
                let mut line = Vec::new();
                while from.read_until(0, &mut line).await.unwrap_or(0) > 0 {
                    let call: Value = serde_json::from_slice(&line[..line.len() - 1]).unwrap();
                    line.clear();
                    for said in script.answer(&call, &start) {
                        let mut bytes = said.to_string().into_bytes();
                        bytes.push(0);
                        if to.write_all(&bytes).await.is_err() {
                            return;
                        }
                    }
                }
            });
            let mut view = View::over(Arc::new(Cdp::over(from, to)), place).await?;
            view.closing = Some((self.closes_in, self.closed.clone()));
            Ok(view)
        }

        fn answer(&self, call: &Value, start: &str) -> Vec<Value> {
            let method = call["method"].as_str().unwrap();
            let asked = (method.to_string(), call["params"].clone());
            self.asked.lock().unwrap().push(asked);
            let at = self.at.lock().unwrap().clone();
            let result = match method {
                "Target.createTarget" => json!({"targetId": "T"}),
                "Target.createBrowserContext" => json!({"browserContextId": "W"}),
                "Page.getFrameTree" => {
                    // A page that names its document is a new one.
                    let page = self.page.lock().unwrap();
                    let document = page.as_ref().and_then(|p| p["document"].as_str());
                    let loader = document.unwrap_or("L");
                    json!({"frameTree": {"frame": {"id": "T", "loaderId": loader}}})
                }
                "Page.getNavigationHistory" => json!({"currentIndex": 1, "entries": [
                    {"id": 1, "url": "about:blank"},
                    {"id": 2, "url": at.unwrap_or(start.to_string())},
                ]}),
                "Accessibility.getFullAXTree" if self.hangs.load(Ordering::SeqCst) => return vec![],
                "Accessibility.getFullAXTree" => json!({"nodes": [
                    {"nodeId": "1", "role": {"value": "RootWebArea"}, "childIds": ["2"]},
                    {"nodeId": "2", "role": {"value": "StaticText"},
                     "name": {"value": *self.words.lock().unwrap()}},
                ]}),
                "Page.getLayoutMetrics" => {
                    json!({"cssVisualViewport": {"clientWidth": 400, "clientHeight": 600}})
                }
                "Page.captureScreenshot" => json!({"data": "cGljdHVyZQ=="}),
                "Runtime.callFunctionOn" => json!({"result": {"value": ""}}),
                "Runtime.evaluate" if call["params"]["returnByValue"] == json!(true) => {
                    json!({"result": {"value": *self.page.lock().unwrap()}})
                }
                "Runtime.evaluate" => {
                    json!({"result": {"value": self.signed.load(Ordering::SeqCst)}})
                }
                _ => json!({}),
            };
            let mut said = vec![json!({"id": call["id"], "result": result})];
            said.append(&mut self.says.lock().unwrap());
            if method == "Target.createTarget" {
                said.push(json!({"method": "Target.attachedToTarget", "params": {
                    "sessionId": "S", "targetInfo": {"targetId": "T", "type": "page"},
                }}));
            }
            said
        }
    }

    #[tokio::test]
    async fn a_page_off_the_site_is_neither_shown_nor_driven() {
        let script = Script::default();
        let place = Place::of(&crate::enrolled::tests::acme());
        let view = script.view(place).await.unwrap();
        // The rules come before anything is loaded.
        let order: Vec<String> = script
            .asked
            .lock()
            .unwrap()
            .iter()
            .map(|a| a.0.clone())
            .collect();
        let nth = |m: &str| {
            order
                .iter()
                .position(|o| o == m)
                .unwrap_or_else(|| panic!("{m}"))
        };
        for rule in [
            "Browser.setDownloadBehavior",
            "Fetch.enable",
            "Page.setInterceptFileChooserDialog",
        ] {
            assert!(nth(rule) < nth("Page.navigate"), "{rule}: {order:?}");
        }
        assert!(view.look((400, 600)).await.unwrap().picture.is_some());
        for off in [
            "https://img.cdn.example/x",
            "https://elsewhere.example/billing",
            "http://app.acme.example/billing",
            "chrome-error://chromewebdata/",
            "file:///etc/passwd",
        ] {
            *script.at.lock().unwrap() = Some(off.into());
            script.signed.store(true, Ordering::SeqCst);
            let look = view.look((400, 600)).await.unwrap();
            assert!(look.picture.is_none() && !look.signed_in, "{off}");
            assert!(view.type_text("x").await.is_err(), "{off}");
        }
        assert!(script.was_asked("Input.insertText").is_empty());
        // On the site and not where it starts, the account's name is not
        // yet being signed in.
        for still_asking in [
            "https://login.acme.example/code",
            "https://login.acme.example/billing",
            "https://app.acme.example/billing/code",
        ] {
            *script.at.lock().unwrap() = Some(still_asking.into());
            assert!(!view.look((400, 600)).await.unwrap().signed_in);
        }
    }

    /// The owner's own machine and network are what matters most to be told of.
    #[test]
    fn a_blocked_address_is_told_as_well_as_a_name() {
        for (asked, told) in [
            ("more.example", Some("more.example")),
            ("MORE.example", Some("more.example")),
            ("more.example.", Some("more.example")),
            ("*.more.example", None),
            ("127.0.0.1", Some("127.0.0.1")),
            ("[::1]", Some("::1")),
            ("::1", Some("::1")),
            ("localhost", Some("localhost")),
            ("(unreadable)", None),
            ("<b>call us</b>", None),
        ] {
            assert_eq!(plain(asked).as_deref(), told, "{asked}");
        }
    }

    /// The rule itself, where no real browser is: what each document a page
    /// asks for is answered with.
    #[tokio::test]
    async fn a_main_page_is_let_load_only_from_the_sites_own_hosts() {
        let script = Script::default();
        let place = Place::of(&crate::enrolled::tests::acme());
        let view = script.view(place).await.unwrap();
        let (own, asset) = ("https://login.acme.example/", "https://img.cdn.example/");
        let asked = [
            ("own", json!("S"), json!("T"), own, true),
            ("asset", json!("S"), json!("T"), asset, false),
            (
                "elsewhere",
                json!("S"),
                json!("T"),
                "https://elsewhere.example/",
                false,
            ),
            // The proxy has the say over what a frame fetches.
            ("framed", json!("S"), json!("F"), asset, true),
            ("no frame named", json!("S"), Value::Null, asset, false),
            ("a tab not known", json!("X"), json!("F"), asset, false),
        ];
        for (id, session, frame, url, _) in &asked {
            script.says.lock().unwrap().push(json!({
                "method": "Fetch.requestPaused", "sessionId": session,
                "params": {"requestId": id, "frameId": frame, "request": {"url": url}},
            }));
        }
        view.look((400, 600)).await.unwrap();
        let ids = |method: &str| -> Vec<Value> {
            let of = script.was_asked(method);
            of.into_iter().map(|p| p["requestId"].clone()).collect()
        };
        for _ in 0..200 {
            if ids("Fetch.continueRequest").len() + ids("Fetch.failRequest").len() == asked.len() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for (id, _, _, _, may) in &asked {
            let let_go = ids("Fetch.continueRequest").contains(&json!(id));
            let stopped = ids("Fetch.failRequest").contains(&json!(id));
            assert_eq!((let_go, stopped), (*may, !*may), "{id}");
        }
    }

    /// The reading rule, where no real browser is. The real one's part is in
    /// `wall_tests`.
    #[tokio::test]
    async fn a_view_opened_to_read_lets_only_reads_out() {
        let script = Script::default();
        let site = crate::enrolled::tests::acme();
        let view = script.view(Visit::reading(&site).place).await.unwrap();
        assert_eq!(view.refused().unwrap(), []);
        let attached = |session: &str, kind: &str| {
            json!({"method": "Target.attachedToTarget", "params": {
                "sessionId": session, "targetInfo": {"targetId": session, "type": kind},
            }})
        };
        let own = "https://app.acme.example/save?secret=1";
        let asset = "https://img.cdn.example/x";
        let asked = [
            (
                "read",
                "S",
                "T",
                "GET",
                "Document",
                own,
                "Fetch.continueRequest",
            ),
            (
                "off",
                "S",
                "T",
                "GET",
                "Document",
                asset,
                "Fetch.failRequest",
            ),
            (
                "picture",
                "S",
                "T",
                "GET",
                "Image",
                asset,
                "Fetch.continueRequest",
            ),
            ("write", "S", "T", "POST", "Fetch", own, "Fetch.failRequest"),
            (
                "delete",
                "S",
                "T",
                "DELETE",
                "XHR",
                own,
                "Fetch.failRequest",
            ),
            (
                "frame",
                "F",
                "F",
                "GET",
                "Document",
                asset,
                "Fetch.continueRequest",
            ),
            (
                "frame's write",
                "F",
                "F",
                "POST",
                "Document",
                asset,
                "Fetch.failRequest",
            ),
            (
                "worker's write",
                "W",
                "",
                "PUT",
                "Fetch",
                own,
                "Fetch.failRequest",
            ),
            (
                "not known",
                "X",
                "X",
                "GET",
                "Document",
                asset,
                "Fetch.failRequest",
            ),
        ];
        let settled = |method: &'static str, n: usize| {
            let script = script.clone();
            async move {
                for _ in 0..200 {
                    if script.was_asked(method).len() >= n {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                panic!("{method} was not asked {n} times");
            }
        };
        script.says.lock().unwrap().extend([
            attached("F", "iframe"),
            attached("W", "shared_worker"),
            attached("V", "service_worker"),
        ]);
        view.look((400, 600)).await.unwrap();
        // The tab, the frame and the shared worker run; the service worker
        // is neither run nor closed.
        settled("Runtime.runIfWaitingForDebugger", 3).await;
        assert_eq!(script.was_asked("Fetch.enable").len(), 3);
        assert!(script.was_asked("Target.closeTarget").is_empty());
        for (id, session, frame, method, kind, url, _) in &asked {
            script.says.lock().unwrap().push(json!({
                "method": "Fetch.requestPaused", "sessionId": session,
                "params": {"requestId": id, "frameId": frame, "resourceType": kind,
                    "request": {"url": url, "method": method}},
            }));
        }
        let paused = |id: &str, status: u64| {
            json!({
                "method": "Fetch.requestPaused", "sessionId": "S",
                "params": {"requestId": id, "frameId": "T", "resourceType": "Document",
                    "responseStatusCode": status, "request": {"url": own, "method": "GET"},
                    "responseHeaders": [
                        {"name": "Content-Encoding", "value": "gzip"},
                        {"name": "content-security-policy", "value": "img-src x"},
                    ]},
            })
        };
        script
            .says
            .lock()
            .unwrap()
            .extend([paused("page", 200), paused("moved", 302)]);
        view.look((400, 600)).await.unwrap();
        settled("Fetch.fulfillRequest", 1).await;
        settled("Fetch.failRequest", 6).await;
        settled("Fetch.continueRequest", 4).await;
        for (id, .., answer) in &asked {
            let ids = script.was_asked(answer);
            assert!(ids.iter().any(|p| p["requestId"] == json!(id)), "{id}");
        }
        let page = &script.was_asked("Fetch.fulfillRequest")[0];
        assert_eq!(page["requestId"], "page");
        assert_eq!(
            page["responseHeaders"],
            json!([
                {"name": "content-security-policy", "value": "img-src x"},
                {"name": "Content-Security-Policy", "value": "connect-src http: https:"},
            ])
        );
        let refused = view.refused().unwrap();
        let methods: Vec<&str> = refused.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["DELETE", "POST", "POST", "PUT"]);
        assert!(refused.iter().all(|r| !r.path.contains("secret")));
    }

    /// The owner's word is asked of the same page by the same rule.
    #[tokio::test(start_paused = true)]
    async fn saying_so_is_not_being_signed_in() {
        let script = Script::default();
        let place = Place::of(&crate::enrolled::tests::acme());
        let view = script.view(place).await.unwrap();
        script.signed.store(true, Ordering::SeqCst);
        let code = "https://login.acme.example/code".to_string();
        *script.at.lock().unwrap() = Some(code.clone());
        assert_eq!(view.check().await.unwrap(), Some(code));
        *script.at.lock().unwrap() = None;
        assert_eq!(view.check().await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_hand_does_only_what_a_hand_can() {
        let script = Script::default();
        let place = Place::of(&crate::enrolled::tests::acme());
        let view = script.view(place).await.unwrap();
        view.act(&Hand::Click { x: 0.5, y: 0.5 }).await.unwrap();
        let clicks = script.was_asked("Input.dispatchMouseEvent");
        assert_eq!(
            (&clicks[1]["x"], &clicks[1]["y"]),
            (&json!(200.0), &json!(300.0))
        );
        let key = |k: &str| Hand::Key { key: k.into() };
        for refused in [
            Hand::Click { x: 1.5, y: 0.5 },
            Hand::Click {
                x: f64::NAN,
                y: 0.5,
            },
            key("F12"),
            Hand::Back,
        ] {
            assert!(view.act(&refused).await.is_err(), "{refused:?}");
        }
        assert_eq!(script.was_asked("Input.dispatchMouseEvent").len(), 3);
        view.act(&key("SelectAll")).await.unwrap();
        let sent = &script.was_asked("Input.dispatchKeyEvent")[0];
        assert_eq!(
            (
                &sent["key"],
                &sent["code"],
                &sent["commands"],
                &sent["text"]
            ),
            (
                &json!("a"),
                &json!("KeyA"),
                &json!(["selectAll"]),
                &json!("")
            )
        );
        assert!(view.type_text(&"x".repeat(MAX_TEXT + 1)).await.is_err());
        assert!(script.was_asked("Input.insertText").is_empty());
    }
}
