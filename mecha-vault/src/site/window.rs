//! A site opened in an ordinary Chrome window for the owner to sign in to by
//! hand (docs/SITE-SESSIONS-DESIGN.md §3.4), from the vault's side. What runs
//! in the wall is `screen.rs`.
//!
//! It is the site's own wall, profile, lock and proxy. What differs is that
//! nothing drives the browser: there is no debugger, so nothing here can read
//! the page, and the owner's hands reach it as a mouse and a keyboard do.

use std::sync::Arc;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use super::inside::{Inside, PROFILE, RELAY_PORT};
use super::proxy::{Policy, Proxy};
use super::screen::{Ask, Said, Told, CLOSES, LIST_PORT, MOST_SAID, REST_CLOSES, TOLD};
use super::view::{Hand, Unlisted};
use super::{begin, flags, some_hosts, written_out, Wall};
use crate::enrolled::Site;
use crate::HostPattern;

/// A window's width and height, in the page's pixels. [`super::DOTS`] of the
/// screen's to each.
pub type Size = (u16, u16);

/// The nearest to `size` that a window can have. Chrome makes none narrower.
fn fitted((width, height): Size) -> Size {
    (width.clamp(500, 1440), height.clamp(500, 1000))
}

/// Where the wall has the extension, the same on every system.
pub const FILES: &str = "/usr/local/lib/mecha-vault-window";
const EXTENSION: &str = "own-pages.crx";
const UPDATE: &str = "update.xml";
/// The extension as `scripts/vault/pack-window-extension.py` packs it.
const PACKED: &[u8] = include_bytes!("../../disk/window/own-pages.crx");
const ID: &str = include_str!("../../disk/window/id");
/// The longest text typed at once.
const MAX_TEXT: usize = 4000;
/// The largest picture taken from the wall.
const MAX_PICTURE: usize = 16 * 1024 * 1024;

// The vault kills a wall that takes longer than this to end, and a Chrome that
// is killed loses the sign-in. The rest is for the wall's own end.
const _: () =
    assert!(CLOSES.as_secs() + REST_CLOSES.as_secs() + 5 <= 2 * super::END_LIMIT.as_secs());

/// The policy a sign-in window runs under. The usual one, and what an owner
/// at a real window could otherwise reach. It is not the usual browser's:
/// with no developer tools at all, that one cannot be driven either
/// (measured 2026-12-26).
pub fn policy() -> Value {
    let mut policy = flags::policy();
    let more = json!({
        // Its own pages only, and by the extension: `URLBlocklist` stops a
        // page's frames as well as the page.
        "ExtensionInstallBlocklist": ["*"],
        "ExtensionInstallForcelist": [format!("{ID};file://{FILES}/{UPDATE}")],
        "URLBlocklist": [
            "chrome://*", "file://*", "view-source:*", "devtools://*", "data:*", "javascript://*",
        ],
        // The extension is not in a private window.
        "IncognitoModeAvailability": 1,
        "BrowserGuestModeEnabled": false,
        "BrowserAddPersonEnabled": false,
        // Its dictionary is fetched from Google as each window starts, and
        // `SpellcheckEnabled` stops the checking and not the fetch.
        "SpellcheckLanguageBlocklist": ["en-US"],
        // Asks Google about each password that is typed.
        "PasswordLeakDetectionEnabled": false,
        "DeveloperToolsAvailability": 2,
        "DefaultPopupsSetting": 2,
        // The address bar stays in sight.
        "FullscreenAllowed": false,
        "DownloadRestrictions": 3,
        "AllowFileSelectionDialogs": false,
        "PrintingEnabled": false,
        "EditBookmarksEnabled": false,
        "BookmarkBarEnabled": false,
        "CommandLineFlagSecurityWarningsEnabled": false,
        // Where it left off. The flag alone brings the pages back and lets a
        // cookie that is only for the session go when the window closes.
        "RestoreOnStartup": 1,
    });
    for (name, value) in more.as_object().expect("an object") {
        policy[name] = value.clone();
    }
    policy
}

/// What a wall has at [`FILES`], and `policy.json`, which goes where Chrome
/// reads its policy. For the scripts that build and install one.
pub fn files() -> [(&'static str, Vec<u8>); 3] {
    let update = format!(
        "<?xml version='1.0' encoding='UTF-8'?>\n\
         <gupdate xmlns='http://www.google.com/update2/response' protocol='2.0'>\
         <app appid='{ID}'><updatecheck codebase='file://{FILES}/{EXTENSION}' version='1'/></app>\
         </gupdate>\n"
    );
    [
        (EXTENSION, PACKED.to_vec()),
        (UPDATE, update.into_bytes()),
        ("policy.json", format!("{:#}\n", policy()).into_bytes()),
    ]
}

/// The usual browser's flags, less those a window cannot have.
fn args(no_sandbox: bool, size: Size) -> Vec<String> {
    flags::browser_args(RELAY_PORT, PROFILE, no_sandbox)
        .into_iter()
        .filter(|arg| !NOT_A_WINDOWS.contains(&arg.as_str()))
        .map(|arg| match arg.starts_with("--proxy-bypass-list=") {
            // The extension asks the wall, and not the vault, for its list.
            true => format!("{arg};127.0.0.1:{LIST_PORT}"),
            false => arg,
        })
        .chain([
            // Cookies that end with the browser are kept, as in the other
            // kind of session. The tabs are not (`screen.rs`).
            "--restore-last-session".into(),
            // Google's own build adds two extensions of its own and asks
            // Google for them, whatever the policy says of installing any.
            "--disable-default-apps".into(),
            "--window-position=0,0".into(),
            format!("--window-size={},{}", size.0, size.1),
            format!("--force-device-scale-factor={}", super::DOTS),
        ])
        .collect()
}

const NOT_A_WINDOWS: &[&str] = &[
    "--headless=new",
    "--remote-debugging-pipe",
    "--window-size=1280,900",
    "--disable-extensions",
    // With it Chrome never installs the extension, and says nothing.
    "--disable-background-networking",
];

/// The addresses a main page may have, as the extension is given them.
/// None has a port, as no enrolled site's start has one.
fn own(hosts: &[HostPattern]) -> Vec<String> {
    let name = |s: &str| s.replace('.', "\\.");
    let one = |host: &HostPattern| match host {
        HostPattern::Exact(host) => format!("^https://{}/", name(host)),
        HostPattern::Under(parent) => format!("^https://([^/?#@:]+\\.)+{}/", name(parent)),
    };
    hosts.iter().map(one).collect()
}

/// What the window shows now.
pub struct Picture {
    /// Names what was seen, to ask for the next one with.
    pub seen: u64,
    /// A JPEG. None when nothing changed.
    pub jpeg: Option<Vec<u8>>,
}

/// Both ways to the wall's half.
trait Talk: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Talk for T {}

/// A site's sign-in window. Dropping it kills the wall.
pub struct Window {
    /// Whole questions only: one half read would leave its answer to the next.
    talk: Arc<tokio::sync::Mutex<Box<dyn Talk>>>,
    proxy: Arc<Proxy>,
    unlisted: Unlisted,
    stop: CancellationToken,
    wall: std::sync::Mutex<Option<tokio::task::JoinHandle<bool>>>,
}

impl Drop for Window {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Window {
    /// Opens `site` behind `wall`.
    pub async fn open(wall: Wall, site: &Site, size: Size) -> Result<Window> {
        let reach = super::view::Visit::of(site).reach;
        some_hosts(&reach)?;
        let start = format!("{}{}", site.start, site.path);
        Self::start_with(wall, reach.policy(), own(&site.hosts), start, size).await
    }

    pub(super) async fn start_with(
        wall: Wall,
        policy: Policy,
        own: Vec<String>,
        start: String,
        size: Size,
    ) -> Result<Window> {
        let size = fitted(size);
        let tell = |browser, _, no_sandbox| {
            let mut told = serde_json::to_value(Inside {
                browser,
                args: args(no_sandbox, size),
                probe: !no_sandbox,
                // The policy stops the fetch of one here.
                dictionaries: None,
            })?;
            told[TOLD] = serde_json::to_value(Told {
                width: size.0,
                height: size.1,
                dots: super::DOTS as u16,
                own,
                start,
            })?;
            Ok(serde_json::to_vec(&told)?)
        };
        let begun = begin(wall, tell, policy, |mut talk| async move {
            match hear(&mut talk).await? {
                Said::Ready => Ok(talk),
                Said::Not { why } => bail!("{why}"),
                _ => bail!("the sign-in window said something else where it says it is open"),
            }
        })
        .await?;
        Ok(Window {
            talk: Arc::new(tokio::sync::Mutex::new(Box::new(begun.talk))),
            proxy: begun.proxy,
            unlisted: Unlisted::default(),
            stop: begun.stop,
            wall: std::sync::Mutex::new(Some(begun.wall)),
        })
    }

    /// Asks one thing and takes the whole answer, in a task of its own:
    /// whoever asked may stop waiting half way.
    async fn ask(&self, ask: Ask) -> Result<(Said, Vec<u8>)> {
        let mut talk = self.talk.clone().lock_owned().await;
        let asked = Zeroizing::new(serde_json::to_vec(&ask)?);
        if asked.len() > MOST_SAID {
            bail!("that is too much to type at once");
        }
        let answered = tokio::spawn(async move {
            talk.write_u32(asked.len() as u32).await?;
            talk.write_all(&asked).await?;
            talk.flush().await?;
            let said = hear(&mut *talk).await?;
            let mut picture = Vec::new();
            if let Said::Picture { bytes, .. } = said {
                let bytes = bytes as usize;
                if bytes > MAX_PICTURE {
                    bail!("the sign-in window sent a picture of {bytes} bytes");
                }
                picture.resize(bytes, 0);
                talk.read_exact(&mut picture).await?;
            }
            Ok((said, picture))
        });
        let answered = answered.await.context("the sign-in window")?;
        if answered.is_err() {
            // What is left of an answer would be taken for the next one.
            self.stop.cancel();
        }
        answered.context("the sign-in window has closed")
    }

    pub async fn look(&self, seen: Option<u64>) -> Result<Picture> {
        match self.ask(Ask::Look { seen }).await? {
            (Said::Picture { seen, .. }, jpeg) => Ok(Picture {
                seen,
                jpeg: Some(jpeg),
            }),
            (Said::Same, _) => Ok(Picture {
                seen: seen.context("nothing was seen before")?,
                jpeg: None,
            }),
            (Said::Not { why }, _) => bail!("{why}"),
            _ => bail!("the sign-in window did not say what it shows"),
        }
    }

    async fn done(&self, ask: Ask) -> Result<()> {
        match self.ask(ask).await?.0 {
            Said::Done => Ok(()),
            Said::Not { why } => bail!("{why}"),
            _ => bail!("the sign-in window did not say it was done"),
        }
    }

    pub async fn act(&self, hand: Hand) -> Result<()> {
        self.done(match hand {
            Hand::Click { x, y } => Ask::Click { x, y },
            Hand::Scroll { x, y, dy } => Ask::Scroll { x, y, dy },
            Hand::Key { key } => Ask::Key { key },
            Hand::Back => Ask::Back,
        })
        .await
    }

    pub async fn type_text(&self, text: &str) -> Result<()> {
        if text.chars().count() > MAX_TEXT {
            bail!("that is too much to type at once");
        }
        let text = text.to_string();
        self.done(Ask::Type { text }).await
    }

    /// Hosts the site has wanted that are not on its list.
    pub fn unlisted(&self) -> Vec<String> {
        let refused = self.proxy.refusals().into_iter();
        let unlisted = refused.filter(|r| r.reason == super::proxy::Reason::NotAllowed);
        self.unlisted.with(unlisted.map(|r| r.host))
    }

    /// Closes the browser and waits for its profile, which is where being
    /// signed in is kept. Asked again, it has already ended.
    pub async fn end(&self) -> Result<()> {
        let wall = self.wall.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some(wall) = wall else { return Ok(()) };
        let asked = async {
            let mut talk = self.talk.lock().await;
            let end = serde_json::to_vec(&Ask::End)?;
            talk.write_u32(end.len() as u32).await?;
            talk.write_all(&end).await?;
            anyhow::Ok(talk.flush().await?)
        };
        // One that cannot be asked has ended, and how is the wall's to say.
        let _ = tokio::time::timeout(super::END_LIMIT, asked).await;
        written_out(wall, &self.stop).await
    }
}

async fn hear(talk: &mut (impl AsyncRead + Unpin + ?Sized)) -> Result<Said> {
    let len = talk.read_u32().await.context("it said nothing")? as usize;
    if len > MOST_SAID {
        bail!("it said something {len} bytes long");
    }
    let mut said = vec![0; len];
    talk.read_exact(&mut said).await?;
    serde_json::from_slice(&said).context("what it said")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A window with a script for a wall: what was asked of it is in the list,
    /// and what it shows changes each time a hand does something.
    pub(crate) fn scripted(asked: Arc<std::sync::Mutex<Vec<String>>>) -> Window {
        let (ours, mut theirs) = tokio::io::duplex(64 * 1024);
        let wall = tokio::spawn(async move {
            let mut now = 1;
            loop {
                let Ok(len) = theirs.read_u32().await else {
                    return false;
                };
                let mut ask = vec![0; len as usize];
                theirs.read_exact(&mut ask).await.unwrap();
                let ask: Ask = serde_json::from_slice(&ask).unwrap();
                let (said, picture) = match &ask {
                    Ask::End => {
                        asked.lock().unwrap().push("end".into());
                        return true;
                    }
                    Ask::Look { seen } if *seen == Some(now) => (Said::Same, vec![]),
                    Ask::Look { .. } => {
                        let picture = format!("picture {now}").into_bytes();
                        let bytes = picture.len() as u32;
                        (Said::Picture { seen: now, bytes }, picture)
                    }
                    hand => {
                        asked.lock().unwrap().push(format!("{hand:?}"));
                        now += 1;
                        (Said::Done, vec![])
                    }
                };
                let said = serde_json::to_vec(&said).unwrap();
                theirs.write_u32(said.len() as u32).await.unwrap();
                theirs.write_all(&said).await.unwrap();
                theirs.write_all(&picture).await.unwrap();
            }
        });
        let stop = CancellationToken::new();
        Window {
            talk: Arc::new(tokio::sync::Mutex::new(Box::new(ours))),
            proxy: Arc::new(Proxy::new(Policy::only(|_| false), stop.clone())),
            unlisted: Unlisted::default(),
            stop,
            wall: std::sync::Mutex::new(Some(wall)),
        }
    }

    /// A look whose answer never reached the page takes nothing from the next.
    #[tokio::test]
    async fn a_refused_host_is_told_for_as_long_as_the_window_is_open() {
        let window = scripted(Default::default());
        for host in ["cdn.example", "codes.example"] {
            let (mut chrome, wall) = tokio::io::duplex(4096);
            window.proxy.serve(wall);
            let ask = format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n");
            chrome.write_all(ask.as_bytes()).await.unwrap();
            let mut said = Vec::new();
            chrome.read_to_end(&mut said).await.unwrap();
            assert!(said.starts_with(b"HTTP/1.1 403"), "it was let through");
            assert!(window.unlisted().contains(&host.to_string()));
        }
        assert_eq!(window.unlisted(), ["cdn.example", "codes.example"]);
    }

    /// Whoever asked for a picture may be gone before it is all there, and
    /// the next one asked for is still whole.
    #[tokio::test]
    async fn an_answer_nobody_waited_for_is_not_taken_for_the_next() {
        let window = scripted(Arc::default());
        for _ in 0..20 {
            let mut look = std::pin::pin!(window.look(None));
            // Asked, and given up at once.
            assert!(futures::poll!(look.as_mut()).is_pending());
        }
        let look = window.look(None).await.unwrap();
        assert_eq!(look.jpeg.unwrap(), b"picture 1");
        window.type_text("a").await.unwrap();
        assert_eq!(window.look(Some(1)).await.unwrap().seen, 2);
        window.end().await.unwrap();
    }

    #[test]
    fn the_extension_was_packed_from_the_files_here() {
        for file in [
            &include_bytes!("../../disk/window/own-pages.js")[..],
            include_bytes!("../../disk/window/rules.json"),
        ] {
            assert!(
                PACKED.windows(file.len()).any(|at| at == file),
                "run scripts/vault/pack-window-extension.py"
            );
        }
        let script = include_str!("../../disk/window/own-pages.js");
        assert!(script.contains(&format!("127.0.0.1:{LIST_PORT}")));
        assert!(ID.len() == 32 && ID.bytes().all(|b| (b'a'..=b'p').contains(&b)));
    }

    /// Each flag left out is one the usual browser has, or leaving it out
    /// says nothing.
    #[test]
    fn a_window_is_the_usual_browser_less_what_a_window_cannot_have() {
        let usual = flags::browser_args(RELAY_PORT, PROFILE, false);
        let window = args(false, (900, 700));
        for left_out in NOT_A_WINDOWS {
            assert!(usual.iter().any(|a| a == left_out), "{left_out}");
            assert!(!window.iter().any(|a| a == left_out), "{left_out}");
        }
        assert!(!window.iter().any(|a| a.contains("remote-debugging")));
        for kept in [
            "--host-resolver-rules=",
            "--proxy-server=",
            "--disable-quic",
        ] {
            assert!(window.iter().any(|a| a.starts_with(kept)), "{kept}");
        }
        let past = window
            .iter()
            .find(|a| a.starts_with("--proxy-bypass-list="));
        assert_eq!(
            past.unwrap(),
            "--proxy-bypass-list=<-loopback>;127.0.0.1:3129"
        );
    }

    #[test]
    fn a_windows_policy_is_the_usual_one_and_more() {
        let (usual, window) = (flags::policy(), policy());
        for (name, value) in usual.as_object().unwrap() {
            assert_eq!(&window[name], value, "{name}");
        }
        assert!(usual.get("ExtensionInstallForcelist").is_none());
        assert_eq!(
            window["ExtensionInstallForcelist"][0],
            format!("{ID};file:///usr/local/lib/mecha-vault-window/update.xml")
        );
    }

    #[test]
    fn a_host_on_the_list_is_written_so_that_only_it_matches() {
        let hosts = ["bank.example", "*.shop.example"].map(|h| HostPattern::parse(h).unwrap());
        assert_eq!(
            own(&hosts),
            [
                r"^https://bank\.example/",
                r"^https://([^/?#@:]+\.)+shop\.example/"
            ]
        );
    }
}
