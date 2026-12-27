//! The owner's hand on a running browse (`docs/BROWSER-DESIGN.md` §7): look
//! at the page, pause the model, take the controls, hand them back.
//!
//! **A Unix socket in the browse's own record directory**
//! ([`crate::browser::record`]), because the browse may run in another
//! process than the web app's. It exists while the browse does: nothing to
//! clear when it ends, and no picture of a live page is written anywhere.
//!
//! **Who can reach it.** The directory is the owner's alone (0700). A shell
//! a model runs does not reach it: Seatbelt refuses every Unix socket when
//! the network is closed, and the Linux jail does not hold this directory.
//!
//! **What it can do** is what a hand at the page could: a click, a key, some
//! text, a scroll, back. Every address still goes through the proxy's
//! policy, and there is no word here for an address, a script or a file.
//!
//! **The model sees what the owner does.** The next reading is of the page
//! as the owner left it, so the web app says not to sign in here.
//!
//! One request a connection: a line of JSON each way.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::browser::page::Hands;

const SOCKET: &str = "live";
/// How long a paused or taken browse waits for the owner's next act. A run
/// is not held for ever by a page someone closed.
pub const HOLD: Duration = Duration::from_secs(30 * 60);
/// How long the owner's hand waits for a step under way to finish.
const STEP_WAIT: Duration = Duration::from_secs(5);
const ASK_TIMEOUT: Duration = Duration::from_secs(15);
/// Longer than the asker waits. A connection closed with no reply says the
/// browse has ended, so a slow answer must time out at the asker first.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REQUEST: u64 = 64 * 1024;
const MAX_REPLY: u64 = 16 * 1024 * 1024;
const MAX_ACTS: usize = 50;
const MAX_TYPED: usize = 2000;
/// Connections answered at once.
const MAX_ASKING: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The model drives.
    Running,
    /// Nobody does: the model's next action waits.
    Paused,
    /// The owner does.
    Yours,
}

/// One act of the owner's. A place is a fraction of the picture's width and
/// height, so the page showing it need not know the browser's size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Act {
    Click { x: f64, y: f64 },
    Scroll { x: f64, y: f64, dy: f64 },
    Text { text: String },
    Key { key: String },
    Back,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "op")]
pub enum Request {
    Look,
    Pause,
    Take,
    /// Give the controls back, or end a pause.
    Resume,
    Act {
        acts: Vec<Act>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The page now, a JPEG in base64. `None` before the first page and
    /// while it will not be drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// Why the request was not done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

#[derive(Debug)]
struct State {
    /// When the owner last did something, for [`HOLD`].
    touched: Instant,
    /// The owner acted on the page since the model last read it. Scrolling
    /// is looking: what was read, and its references, stand.
    acted: bool,
    hands: Option<Hands>,
}

/// Whether any of `acts` can leave another page than the one there was.
fn changes(acts: &[Act]) -> bool {
    acts.iter().any(|act| !matches!(act, Act::Scroll { .. }))
}

#[derive(Debug)]
struct Shared {
    mode: watch::Sender<Mode>,
    state: Mutex<State>,
    /// One hand on the page at a time: a step of the model's, or an act of
    /// the owner's.
    page: tokio::sync::Mutex<()>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn mode(&self) -> Mode {
        *self.mode.borrow()
    }
}

/// The browse's end of it. Dropping it closes the view.
#[derive(Debug)]
pub struct Control {
    shared: Arc<Shared>,
    serving: tokio::task::JoinHandle<()>,
    socket: std::path::PathBuf,
}

impl Drop for Control {
    fn drop(&mut self) {
        self.serving.abort();
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// The model's turn at the page.
#[derive(Debug)]
pub struct Turn<'a> {
    shared: &'a Shared,
    _page: tokio::sync::MutexGuard<'a, ()>,
    /// The owner acted since the model's last turn, so what it was shown is
    /// not the page there now.
    pub changed: bool,
}

impl Turn<'_> {
    /// The model is shown the page as it now is. Until then every turn says
    /// `changed`: a call can end before it reads (review of #1207).
    pub fn shown(&self) {
        self.shared.state().acted = false;
    }
}

impl Control {
    /// Listen in `dir`, a browse's record.
    pub fn serve(dir: &Path) -> Result<Control> {
        let socket = dir.join(SOCKET);
        let listener = UnixListener::bind(&socket)
            .with_context(|| format!("listening at {}", socket.display()))?;
        let shared = Arc::new(Shared {
            mode: watch::Sender::new(Mode::Running),
            state: Mutex::new(State {
                touched: Instant::now(),
                acted: false,
                hands: None,
            }),
            page: tokio::sync::Mutex::new(()),
        });
        let serving = tokio::spawn(accept(listener, Arc::clone(&shared)));
        Ok(Control {
            shared,
            serving,
            socket,
        })
    }

    /// As the owner asks over the socket, for a test whose clock is held.
    #[cfg(test)]
    pub(crate) fn hold_as(&self, mode: Mode) {
        self.shared.state().touched = Instant::now();
        self.shared.mode.send_replace(mode);
    }

    /// As after an act of the owner's, for a test with no page to act on.
    #[cfg(test)]
    pub(crate) fn used_by_the_owner(&self) {
        self.shared.state().acted = true;
    }

    /// The page there is now, or that there is none.
    pub fn hands(&self, hands: Option<Hands>) {
        self.shared.state().hands = hands;
    }

    /// Wait until the model may act. An error is what it is told instead.
    pub async fn turn(&self, cancel: Option<&CancellationToken>) -> Result<Turn<'_>> {
        let mut mode = self.shared.mode.subscribe();
        loop {
            let cancelled = async {
                match cancel {
                    Some(token) => token.cancelled().await,
                    None => std::future::pending().await,
                }
            };
            let until = self.shared.state().touched + HOLD;
            tokio::select! {
                // In this order: with the model driving, the time since the
                // owner's last act is nobody's pause (review of #1207).
                biased;
                _ = cancelled => bail!("the run was stopped"),
                _ = mode.wait_for(|m| *m == Mode::Running) => {}
                _ = tokio::time::sleep_until(until) => {
                    // The owner may have acted while this slept.
                    if self.shared.state().touched + HOLD > Instant::now() {
                        continue;
                    }
                    bail!(
                        "the owner paused this browser and has not come back to it. Stop here, \
                         and say what is left to do"
                    );
                }
            }
            let page = self.shared.page.lock().await;
            // Taken again while this waited for the page.
            if self.shared.mode() == Mode::Running {
                let changed = self.shared.state().acted;
                return Ok(Turn {
                    shared: &self.shared,
                    _page: page,
                    changed,
                });
            }
        }
    }
}

async fn accept(listener: UnixListener, shared: Arc<Shared>) {
    // Dropped with this task, and every connection with it.
    let mut asking = tokio::task::JoinSet::new();
    loop {
        while asking.try_join_next().is_some() {}
        if asking.len() >= MAX_ASKING {
            asking.join_next().await;
            continue;
        }
        match listener.accept().await {
            Ok((stream, _)) => {
                let shared = Arc::clone(&shared);
                asking.spawn(async move {
                    let _ = tokio::time::timeout(ANSWER_TIMEOUT, answer(stream, &shared)).await;
                });
            }
            Err(e) => {
                tracing::warn!("the browser's live view missed a request: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

async fn answer(stream: UnixStream, shared: &Shared) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    BufReader::new(read.take(MAX_REQUEST))
        .read_line(&mut line)
        .await?;
    let refused = match serde_json::from_str::<Request>(&line) {
        Ok(request) => handle(request, shared).await.err(),
        Err(_) => Some(anyhow::anyhow!("not a request this browser knows")),
    };
    let hands = shared.state().hands.clone();
    let (address, picture) = match &hands {
        Some(hands) => (hands.address().await.ok(), hands.picture().await.ok()),
        None => (None, None),
    };
    use base64::Engine;
    let reply = Reply {
        mode: shared.mode(),
        address,
        picture: picture.map(|p| base64::engine::general_purpose::STANDARD.encode(p)),
        refused: refused.map(|e| format!("{e:#}")),
    };
    let mut out = serde_json::to_vec(&reply)?;
    out.push(b'\n');
    write.write_all(&out).await?;
    Ok(())
}

async fn handle(request: Request, shared: &Shared) -> Result<()> {
    let to = |mode: Mode| {
        shared.state().touched = Instant::now();
        shared.mode.send_replace(mode);
    };
    match request {
        Request::Look => {}
        Request::Pause => to(Mode::Paused),
        Request::Take => to(Mode::Yours),
        Request::Resume => to(Mode::Running),
        Request::Act { acts } => {
            ensure!(
                shared.mode() == Mode::Yours,
                "take the controls before using the page"
            );
            check(&acts)?;
            shared.state().touched = Instant::now();
            let _page = tokio::time::timeout(STEP_WAIT, shared.page.lock())
                .await
                .context("the browser is still finishing a step: try again in a moment")?;
            // Handed back while this waited: the page is the model's again.
            ensure!(
                shared.mode() == Mode::Yours,
                "the controls were handed back"
            );
            let hands = {
                let mut state = shared.state();
                let hands = state.hands.clone().context("no page is open yet")?;
                // Before the act: one that fails part way still happened.
                state.acted |= changes(&acts);
                hands
            };
            for act in &acts {
                hands.act(act).await?;
            }
        }
    }
    Ok(())
}

fn check(acts: &[Act]) -> Result<()> {
    ensure!(acts.len() <= MAX_ACTS, "too much at once");
    for act in acts {
        match act {
            Act::Click { x, y } | Act::Scroll { x, y, .. } => ensure!(
                (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y),
                "that is not a place on the page"
            ),
            Act::Text { text } => {
                ensure!(
                    text.chars().count() <= MAX_TYPED,
                    "at most {MAX_TYPED} characters at a time"
                )
            }
            Act::Key { key } => ensure!(key_code(key).is_some(), "not a key this view sends"),
            Act::Back => {}
        }
        if let Act::Scroll { dy, .. } = act {
            ensure!(dy.abs() <= 10_000.0, "too far to scroll at once");
        }
    }
    Ok(())
}

/// The keys the view sends that are not text: name to Windows key code,
/// which is what the page's own handlers read.
pub(super) fn key_code(key: &str) -> Option<u32> {
    Some(match key {
        "Backspace" => 8,
        "Tab" => 9,
        "Enter" => 13,
        "Escape" => 27,
        "PageUp" => 33,
        "PageDown" => 34,
        "End" => 35,
        "Home" => 36,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "Delete" => 46,
        _ => return None,
    })
}

/// Ask the browse whose record is `dir`. `None`: it is not running, or runs
/// without a live view.
pub async fn ask(dir: &Path, request: &Request) -> Result<Option<Reply>> {
    let mut stream = match UnixStream::connect(dir.join(SOCKET)).await {
        Ok(stream) => stream,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::ConnectionRefused
                    // A path too long for a socket, which `serve` could not
                    // listen at either.
                    | std::io::ErrorKind::InvalidInput
            ) =>
        {
            return Ok(None)
        }
        Err(e) => return Err(e).context("reaching the browser"),
    };
    let asked = async {
        let mut line = serde_json::to_vec(request)?;
        line.push(b'\n');
        stream.write_all(&line).await?;
        let mut reply = String::new();
        BufReader::new(stream.take(MAX_REPLY))
            .read_line(&mut reply)
            .await?;
        anyhow::Ok(reply)
    };
    let reply = tokio::time::timeout(ASK_TIMEOUT, asked)
        .await
        .context("the browser did not answer in time")??;
    // It ended with the question asked.
    if reply.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&reply)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A socket's path is short, and a test directory's is not.
    struct Short(std::path::PathBuf);
    impl Short {
        fn new() -> Short {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let dir = std::path::PathBuf::from(format!("/tmp/mecha-ctl-{}", &id[..12]));
            crate::create_private_dir(&dir).unwrap();
            Short(dir)
        }
    }
    impl Drop for Short {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn asked(dir: &Short, request: Request) -> Reply {
        ask(&dir.0, &request).await.unwrap().unwrap()
    }

    async fn waits(control: &Control) -> bool {
        tokio::time::timeout(Duration::from_millis(100), control.turn(None))
            .await
            .is_err()
    }

    #[tokio::test]
    async fn the_model_waits_while_paused_or_taken_and_goes_on_after() {
        let dir = Short::new();
        let control = Control::serve(&dir.0).unwrap();
        assert!(!waits(&control).await, "the control: nothing holds it");
        for hold in [Request::Pause, Request::Take] {
            asked(&dir, hold).await;
            assert!(waits(&control).await);
            assert_eq!(asked(&dir, Request::Resume).await.mode, Mode::Running);
            // Nothing was done to the page, so what the model read stands.
            assert!(!control.turn(None).await.unwrap().changed);
        }
    }

    #[test]
    fn scrolling_is_looking_and_not_using_the_page() {
        let scroll = Act::Scroll {
            x: 0.5,
            y: 0.5,
            dy: 40.0,
        };
        assert!(!changes(&[scroll.clone(), scroll.clone()]));
        assert!(changes(&[scroll, Act::Back]));
    }

    #[tokio::test]
    async fn the_notice_that_the_owner_acted_lasts_until_the_page_is_shown() {
        let dir = Short::new();
        let control = Control::serve(&dir.0).unwrap();
        control.shared.state().acted = true;
        // A turn that ended before it read the page has not spent it.
        for _ in 0..2 {
            assert!(control.turn(None).await.unwrap().changed);
        }
        control.turn(None).await.unwrap().shown();
        assert!(!control.turn(None).await.unwrap().changed);
    }

    #[tokio::test]
    async fn a_stopped_run_does_not_wait_out_a_pause() {
        let dir = Short::new();
        let control = Control::serve(&dir.0).unwrap();
        asked(&dir, Request::Pause).await;
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(control.turn(Some(&cancel)).await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_nobody_comes_back_to_ends_and_does_not_resume() {
        let dir = Short::new();
        let control = Control::serve(&dir.0).unwrap();
        control.shared.mode.send_replace(Mode::Paused);
        let why = control.turn(None).await.unwrap_err().to_string();
        assert!(why.contains("not come back"), "{why}");
        assert_eq!(control.shared.mode(), Mode::Paused);
    }

    /// The negative of the one above: a long browse the owner never touched
    /// is not a pause. Many turns, since an unordered `select!` is a coin.
    #[tokio::test(start_paused = true)]
    async fn a_browse_nobody_paused_outlives_the_hold() {
        let dir = Short::new();
        let control = Control::serve(&dir.0).unwrap();
        tokio::time::advance(HOLD + Duration::from_secs(1)).await;
        for n in 0..40 {
            assert!(control.turn(None).await.is_ok(), "turn {n}");
        }
    }

    #[tokio::test]
    async fn the_page_is_touched_only_with_the_controls_and_only_in_known_ways() {
        let dir = Short::new();
        let _control = Control::serve(&dir.0).unwrap();
        let act = |a: Act| Request::Act { acts: vec![a] };
        for held in [None, Some(Request::Pause)] {
            if let Some(held) = held {
                asked(&dir, held).await;
            }
            let why = asked(&dir, act(Act::Back)).await.refused.unwrap();
            assert!(why.contains("take the controls"), "{why}");
        }
        asked(&dir, Request::Take).await;
        for (bad, says) in [
            (Act::Click { x: 1.5, y: 0.0 }, "not a place"),
            (Act::Key { key: "F12".into() }, "not a key"),
            (
                Act::Text {
                    text: "x".repeat(MAX_TYPED + 1),
                },
                "characters",
            ),
            // The control: a good one gets as far as there being no page.
            (Act::Click { x: 0.5, y: 0.5 }, "no page is open"),
        ] {
            let why = asked(&dir, act(bad)).await.refused.unwrap();
            assert!(why.contains(says), "{why}");
        }
    }

    #[tokio::test]
    async fn the_view_closes_when_the_browse_ends() {
        let dir = Short::new();
        let control = Control::serve(&dir.0).unwrap();
        asked(&dir, Request::Look).await;
        drop(control);
        assert!(ask(&dir.0, &Request::Look).await.unwrap().is_none());
    }
}
