//! The owner's sign-in window, from inside the wall (docs/SITE-SESSIONS-DESIGN.md
//! §3.4): an ordinary Chrome on a screen of its own, with nothing attached to
//! it that drives it. What it shows goes out as pictures, and the owner's
//! mouse and keys come in, on the stream a debugger has in the other kind of
//! session.
//!
//! Compiled into the Linux service and, by the same path, into the first
//! program of a Mac's VM (`disk/init.rs`), so like `inside.rs` it uses only
//! what both have.
//!
//! Each line here is something that failed without a word when it was measured
//! (2026-12-26, §3.4):
//!
//! - *Nothing leaves the wall before the extension's rules are in place.* On
//!   a new profile a page opened at once was loaded before the extension was
//!   in, and on a used one the last session's tabs were: a page that had been
//!   refused was asked for at 5 of 20 starts, and at 16 once one of the two
//!   lists Chrome keeps of them was deleted. So Chrome starts on a blank page,
//!   the relay takes no connection until the extension says its rules are in
//!   and the old tabs closed, and the site is opened after that. A window it
//!   says nothing in is closed.
//! - *Every letter that can be typed is on a key before Chrome starts.* One
//!   put on a key after it typed what the key had before. So a letter on
//!   none is refused, with nothing typed.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Where the extension asks which pages are the site's own. The wall's
/// loopback, past the proxy: the vault is not asked.
pub const LIST_PORT: u16 = 3129;

/// What is shown, beside what `Inside` says of the browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    pub width: u16,
    pub height: u16,
    /// Pixels of the screen to one of the page's.
    pub dots: u16,
    /// What the address of a main page has to match, as regular expressions.
    pub own: Vec<String>,
    pub start: String,
}

/// The field of the instructions that [`Told`] is in. `inside.rs`, which
/// reads the others, passes over it.
pub const TOLD: &str = "window";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Ask {
    /// The picture, unless it is still the one that `seen` names.
    Look {
        seen: Option<u64>,
    },
    /// `x` and `y` are fractions of the picture.
    Click {
        x: f64,
        y: f64,
    },
    Scroll {
        x: f64,
        y: f64,
        dy: f64,
    },
    Key {
        key: String,
    },
    Type {
        text: String,
    },
    Back,
    /// Close the browser as a person does, and let its profile be written.
    /// Not answered: the session ends.
    End,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "said", rename_all = "snake_case")]
pub enum Said {
    /// Said once and first: the site is open and held to its own pages.
    Ready,
    Done,
    /// The picture is the one that was seen.
    Same,
    /// That many bytes of a JPEG follow.
    Picture {
        seen: u64,
        bytes: u32,
    },
    Not {
        why: String,
    },
}

/// The longest thing asked or said, pictures aside.
pub const MOST_SAID: usize = 32 * 1024;

/// Letters an English keyboard has not, put on the keys it has no use for,
/// each with its capital: the rest of the Latin ones, Greek and Cyrillic.
pub const LETTERS: &str = "\
    éÉèÈêÊëËáÁàÀâÂäÄãÃåÅæÆçÇíÍìÌîÎïÏñÑóÓòÒôÔöÖõÕøØœŒúÚùÙûÛüÜýÝÿŸß€£¡¿§\
    ąĄćĆčČďĎđĐęĘěĚğĞıİłŁńŃňŇőŐřŘśŚšŠşŞșȘťŤțȚůŮűŰźŹžŽżŻāĀēĒģĢīĪķĶļĻņŅūŪėĖįĮųŲðÐþÞ\
    αΑβΒγΓδΔεΕζΖηΗθΘιΙκΚλΛμΜνΝξΞοΟπΠρΡσΣτΤυΥφΦχΧψΨωΩς\
    аАбБвВгГдДеЕёЁжЖзЗиИйЙкКлЛмМнНоОпПрРсСтТуУфФхХцЦчЧшШщЩъЪыЫьЬэЭюЮяЯіІїЇєЄґҐ";

#[cfg(target_os = "linux")]
pub use imp::*;

/// How long a browser that was asked to close has.
pub const CLOSES: Duration = Duration::from_secs(8);
/// And then what it leaves running. `window.rs` holds both under what the
/// vault waits, which this file, built into a VM's first program, cannot see.
pub const REST_CLOSES: Duration = Duration::from_secs(4);

#[cfg(target_os = "linux")]
mod imp {
    use std::hash::Hasher;
    use std::io::{Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use anyhow::{bail, Context, Result};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::process::{Child, Command};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        ConnectionExt as _, ImageFormat, Window, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT,
        KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
    };
    use x11rb::protocol::xtest::ConnectionExt as _;
    use x11rb::rust_connection::{DefaultStream, RustConnection};

    use super::super::inside::{install_filter, probe_vm, relay_connection, Inside};
    use super::super::inside::{INSIDE_ENV, RELAY_PORT};
    use super::super::relay::Driver;
    use super::{Ask, Said, Told, CLOSES, LETTERS, LIST_PORT, MOST_SAID, REST_CLOSES, TOLD};

    const SCREEN: &str = "/usr/bin/Xvfb";
    const DISPLAY: &str = "7";
    const SOCKETS: &str = "/tmp/.X11-unix";
    const KEY_FILE: &str = "/tmp/.screen-key";
    /// How long the screen has to come up, and then the extension to say the
    /// site is open. Under the vault's own limit on a start.
    const SCREEN_UP: Duration = Duration::from_secs(8);
    const READY: Duration = Duration::from_secs(15);
    /// Between one way of asking it to and the next. Most have closed in a
    /// tenth of a second.
    const ASKS: Duration = Duration::from_secs(1);
    /// How far a page goes for one turn of a mouse's wheel, in its own pixels.
    const NOTCH: f64 = 53.0;
    const QUALITY: u8 = 70;

    /// Whether the instructions are for a window.
    pub fn told() -> Result<Option<Told>> {
        let told = std::env::var(INSIDE_ENV).unwrap_or_default();
        let mut all: serde_json::Value =
            serde_json::from_str(&told).context("reading the wall's instructions")?;
        match all.get_mut(TOLD).map(serde_json::Value::take) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(told) => Ok(Some(
                serde_json::from_value(told).context("reading what the window shows")?,
            )),
        }
    }

    /// [`super::super::inside::run_inside`], for a window. Returns 0 once the
    /// browser has closed as it was asked to.
    pub async fn run_window(window: Told) -> Result<i32> {
        use std::os::fd::AsFd;
        use tokio::net::unix::pipe::{Receiver, Sender};

        let told = std::env::var(INSIDE_ENV)?;
        let inside: Inside =
            serde_json::from_str(&told).context("reading the wall's instructions")?;
        install_filter().context("installing the browser's filter")?;
        // What outlives the browser's first process is ours to wait for.
        // SAFETY: takes no pointer.
        if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
            return Err(std::io::Error::last_os_error())
                .context("adopting what the browser leaves");
        }
        if inside.probe {
            probe_vm()?;
        }
        let stdin = std::io::stdin().as_fd().try_clone_to_owned()?;
        let stdout = std::io::stdout().as_fd().try_clone_to_owned()?;
        for fd in [&stdin, &stdout] {
            not_waiting(fd)?;
        }
        let (driver, talk, mut opener) = Driver::inside(
            // Unchecked for `run_inside`'s reason.
            Receiver::from_owned_fd_unchecked(stdin)?,
            Sender::from_owned_fd_unchecked(stdout)?,
        )
        .await?;
        let proxy = tokio::net::TcpListener::bind(("127.0.0.1", RELAY_PORT))
            .await
            .context("binding the relay")?;
        let list = tokio::net::TcpListener::bind(("127.0.0.1", LIST_PORT))
            .await
            .context("binding the list")?;
        let ready = Arc::new(tokio::sync::Notify::new());
        let ruled = Arc::new(AtomicBool::new(false));
        let told = serde_json::to_string(&window)?;
        let answers = give_list(list, told, ruled.clone(), ready.clone());

        let connections = async {
            loop {
                match proxy.accept().await {
                    Ok((socket, _)) if ruled.load(Ordering::SeqCst) => {
                        relay_connection(&mut opener, socket)?
                    }
                    Ok(_) => {}
                    Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            }
            #[allow(unreachable_code)]
            Ok::<(), anyhow::Error>(())
        };
        let (mut asks, mut says) = tokio::io::split(talk);
        let work = async {
            let mut open = match open(&inside, &window, &ready).await {
                Ok(open) => open,
                Err(e) => {
                    let why = format!("{e:#}");
                    say(&mut says, &Said::Not { why }, None).await?;
                    // For the words to leave before the connection does.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    return Err(e);
                }
            };
            say(&mut says, &Said::Ready, None).await?;
            tokio::select! {
                ended = open.browser.wait() => bail!("the browser ended by itself ({})", ended?),
                ended = open.screen.wait() => bail!("the screen ended by itself ({})", ended?),
                asked = answer(&mut open.hands, &mut asks, &mut says) => asked?,
            }
            close(&mut open).await
        };
        tokio::select! {
            done = work => done,
            ended = driver.run() => { ended?; bail!("the vault has gone") }
            ended = connections => { ended?; bail!("the relay stopped") }
            _ = answers => bail!("the list stopped"),
        }
    }

    fn not_waiting(fd: &impl std::os::fd::AsRawFd) -> std::io::Result<()> {
        // SAFETY: the descriptor is open for both calls.
        unsafe {
            let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
            if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// Everything that ends with the window. Dropped, it is killed.
    struct Open {
        browser: Child,
        screen: Child,
        hands: Hands,
    }

    async fn open(inside: &Inside, told: &Told, ready: &tokio::sync::Notify) -> Result<Open> {
        if !Path::new(SCREEN).is_file() {
            bail!("the sign-in window needs a screen to draw on: this machine has no {SCREEN} (install the package xvfb)");
        }
        let key = a_key()?;
        let _ = std::fs::DirBuilder::new().create(SOCKETS);
        let (w, h) = (told.width * told.dots, told.height * told.dots);
        let mut screen = Command::new(SCREEN)
            .arg(format!(":{DISPLAY}"))
            .args(["-screen", "0", &format!("{w}x{h}x24")])
            .args(["-nolisten", "tcp", "-nolisten", "local", "-auth", KEY_FILE])
            // Its OpenGL loads the machine's own graphics driver, and NVIDIA's
            // crashes the screen in a wall that shows it no device.
            .args(["-extension", "GLX"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("starting the screen")?;
        let until = Instant::now() + SCREEN_UP;
        let hands = loop {
            if let Some(ended) = screen.try_wait()? {
                bail!("the screen did not start ({ended})");
            }
            match Hands::on(&key, told) {
                Ok(hands) => break hands,
                Err(e) if Instant::now() > until => {
                    return Err(e.context("the screen did not come up"))
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        };
        let mut browser = Command::new(&inside.browser)
            .args(&inside.args)
            .env("DISPLAY", format!(":{DISPLAY}"))
            .env("XAUTHORITY", KEY_FILE)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {}", inside.browser))?;
        tokio::select! {
            ended = browser.wait() => bail!("the browser did not start ({})", ended?),
            ready = tokio::time::timeout(READY, ready.notified()) => if ready.is_err() {
                bail!("the browser did not take the rule that keeps it to the site's own pages, \
                       so nothing was opened in it");
            },
        }
        Ok(Open {
            browser,
            screen,
            hands,
        })
    }

    /// A key to the screen, in the file Chrome reads one from.
    fn a_key() -> Result<[u8; 16]> {
        let mut key = [0; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut key)?;
        let mut entry = vec![0xff, 0xff]; // for any host
        for field in [&b""[..], DISPLAY.as_bytes(), b"MIT-MAGIC-COOKIE-1", &key] {
            entry.extend((field.len() as u16).to_be_bytes());
            entry.extend(field);
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(KEY_FILE)
            .and_then(|mut file| file.write_all(&entry))
            .context("writing the screen's key")?;
        Ok(key)
    }

    /// Asked by the extension: for the list, then to let the browser out, and
    /// last to say the site is open.
    async fn give_list(
        listener: tokio::net::TcpListener,
        list: String,
        ruled: Arc<AtomicBool>,
        ready: Arc<tokio::sync::Notify>,
    ) {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            };
            let (list, ruled, ready) = (list.clone(), ruled.clone(), ready.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let whole = async {
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 {
                        if socket.read_buf(&mut head).await.unwrap_or(0) == 0 {
                            break;
                        }
                    }
                };
                let _ = tokio::time::timeout(Duration::from_secs(5), whole).await;
                let body = match head {
                    asked if asked.starts_with(b"GET /own ") => list.as_str(),
                    asked if asked.starts_with(b"POST /ruled ") => {
                        ruled.store(true, Ordering::SeqCst);
                        "{}"
                    }
                    // Said without the other, it is not this wall's extension.
                    asked if asked.starts_with(b"POST /ready ") && ruled.load(Ordering::SeqCst) => {
                        ready.notify_one();
                        "{}"
                    }
                    _ => return,
                };
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    }

    async fn say(
        to: &mut (impl AsyncWrite + Unpin),
        said: &Said,
        picture: Option<&[u8]>,
    ) -> Result<()> {
        let said = serde_json::to_vec(said)?;
        to.write_all(&(said.len() as u32).to_be_bytes()).await?;
        to.write_all(&said).await?;
        if let Some(picture) = picture {
            to.write_all(picture).await?;
        }
        Ok(to.flush().await?)
    }

    /// Does what is asked until it is to end.
    async fn answer(
        hands: &mut Hands,
        asks: &mut (impl AsyncRead + Unpin),
        says: &mut (impl AsyncWrite + Unpin),
    ) -> Result<()> {
        loop {
            let len = asks.read_u32().await.context("the vault has gone")? as usize;
            if len > MOST_SAID {
                bail!("the vault asked for something {len} bytes long");
            }
            let mut asked = vec![0; len];
            asks.read_exact(&mut asked).await?;
            let ask = serde_json::from_slice(&asked).context("what the vault asked")?;
            asked.fill(0);
            if ask == Ask::End {
                return Ok(());
            }
            if let Ask::Look { seen } = ask {
                match tokio::task::block_in_place(|| hands.look(seen))? {
                    None => say(says, &Said::Same, None).await?,
                    Some((seen, picture)) => {
                        let bytes = picture.len() as u32;
                        say(says, &Said::Picture { seen, bytes }, Some(&picture)).await?
                    }
                }
                continue;
            }
            let said = match hands.act(ask) {
                Ok(()) => Said::Done,
                Err(e) => Said::Not {
                    why: format!("{e:#}"),
                },
            };
            say(says, &said, None).await?;
        }
    }

    /// Closed as a person closes it. Told by a signal, Chrome takes it that
    /// the machine is going down: its first process leaves at once, and the
    /// one writing the cookies ends in the middle of them, with the owner's
    /// sign-in.
    async fn close(open: &mut Open) -> Result<i32> {
        let until = Instant::now() + CLOSES;
        let asked = async {
            loop {
                // Off a menu or a list that has the keys, and then to a key
                // no page can take. A second window is closed the next time.
                open.hands.act(Ask::Key {
                    key: "Escape".into(),
                })?;
                open.hands.close_window()?;
                tokio::time::sleep(ASKS).await;
                // Yes, to a page that asks whether to leave it.
                open.hands.act(Ask::Key {
                    key: "Enter".into(),
                })?;
                tokio::time::sleep(ASKS).await;
            }
            #[allow(unreachable_code)]
            anyhow::Ok(())
        };
        let ended = tokio::select! {
            ended = open.browser.wait() => Some(ended?),
            // Only when the screen is gone, or the time.
            _ = asked => None,
            _ = tokio::time::sleep_until(until.into()) => None,
        };
        let Some(ended) = ended else {
            bail!("the browser did not close when it was asked to");
        };
        // The one child that is not the browser's, so that none is left once
        // the browser's are gone.
        open.screen.kill().await?;
        // Its own time, whatever the first took.
        let until = Instant::now() + REST_CLOSES;
        while any_left()? {
            if Instant::now() > until {
                bail!("the browser closed, and something of it did not end");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(ended.code().unwrap_or(1))
    }

    /// Whether anything of the browser's still runs. What has ended is let go.
    fn any_left() -> std::io::Result<bool> {
        loop {
            // SAFETY: no status is asked for, and nothing else here waits for
            // a child any more.
            match unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } {
                0 => return Ok(true),
                -1 => {
                    let e = std::io::Error::last_os_error();
                    return match e.raw_os_error() {
                        Some(libc::ECHILD) => Ok(false),
                        Some(libc::EINTR) => continue,
                        _ => Err(e),
                    };
                }
                _ => {}
            }
        }
    }

    /// The owner's hands on the screen, and what it shows.
    struct Hands {
        screen: RustConnection,
        root: Window,
        size: (u16, u16),
        shift: u8,
        control: u8,
        alt: u8,
        /// Each letter a key types, with its key and whether it takes shift.
        keys: Vec<(u32, u8, bool)>,
        /// What is left of a turn of the wheel.
        turned: f64,
    }

    /// How X11 names a letter. Nothing but a letter is one: a control has a
    /// name no key does.
    fn symbol(letter: char) -> u32 {
        match letter as u32 {
            latin @ (0x20..=0x7e | 0xa0..=0xff) => latin,
            other => 0x0100_0000 | other,
        }
    }

    const SHIFT: u32 = 0xffe1;
    const CONTROL: u32 = 0xffe3;
    const ALT: u32 = 0xffe9;
    const LEFT: u32 = 0xff51;

    impl Hands {
        fn on(key: &[u8], told: &Told) -> Result<Hands> {
            let socket = std::os::unix::net::UnixStream::connect(format!("{SOCKETS}/X{DISPLAY}"))?;
            let (stream, _) = DefaultStream::from_unix_stream(socket)?;
            let screen = RustConnection::connect_to_stream_with_auth_info(
                stream,
                0,
                b"MIT-MAGIC-COOKIE-1".to_vec(),
                key.to_vec(),
            )?;
            let setup = screen.setup();
            let root = setup.roots[0].root;
            let (first, last) = (setup.min_keycode, setup.max_keycode);
            let map = screen
                .get_keyboard_mapping(first, last - first + 1)?
                .reply()?;
            let mut keys: Vec<(u32, u8, bool)> = Vec::new();
            // Those that type nothing first. Then a player's buttons and the
            // like, which X11 names from here up, a Japanese keyboard's own,
            // and the keys past the navigation ones, less the second names
            // the modifiers have. Not Pause, whose second letter is not
            // shift's, nor four that Chrome acts on and types nothing for.
            const BUTTONS: u32 = 0x1000_0000;
            const PAST: u8 = 120;
            const JAPANESE: std::ops::RangeInclusive<u8> = 98..=102;
            const MODIFIERS: std::ops::RangeInclusive<u8> = 203..=207;
            const NOT: [u8; 5] = [127, 165, 166, 167, 181];
            let (mut spare, mut buttons) = (Vec::new(), Vec::new());
            let each = map.keysyms.chunks(map.keysyms_per_keycode as usize);
            for (key, symbols) in (first..=last).zip(each) {
                if NOT.contains(&key) {
                    continue;
                }
                if symbols.iter().all(|s| *s == 0) {
                    spare.push(key);
                } else if symbols.iter().all(|s| *s == 0 || *s >= BUTTONS)
                    || JAPANESE.contains(&key)
                    || (key >= PAST && !MODIFIERS.contains(&key))
                {
                    buttons.push(key);
                }
                for (shifted, symbol) in symbols.iter().take(2).enumerate() {
                    if *symbol != 0 && !keys.iter().any(|(s, ..)| s == symbol) {
                        keys.push((*symbol, key, shifted == 1));
                    }
                }
            }
            let letters: Vec<u32> = LETTERS.chars().map(symbol).collect();
            let free: Vec<u8> = spare.into_iter().chain(buttons).collect();
            if free.len() < letters.len().div_ceil(2) {
                bail!(
                    "the screen has {} spare keys, too few for the letters",
                    free.len()
                );
            }
            for (key, two) in free.into_iter().zip(letters.chunks(2)) {
                let two = [two[0], *two.get(1).unwrap_or(&two[0])];
                screen.change_keyboard_mapping(1, key, 2, &two)?.check()?;
                keys.retain(|(_, k, _)| *k != key);
                keys.push((two[0], key, false));
                keys.push((two[1], key, true));
            }
            let named = |symbol: u32| {
                let found = keys.iter().find(|(s, ..)| *s == symbol);
                found
                    .map(|k| k.1)
                    .context("the screen has not the keys it should")
            };
            let (shift, control, alt) = (named(SHIFT)?, named(CONTROL)?, named(ALT)?);
            let hands = Hands {
                screen,
                root,
                size: (told.width * told.dots, told.height * told.dots),
                shift,
                control,
                alt,
                keys,
                turned: 0.0,
            };
            hands.settle()?;
            Ok(hands)
        }

        /// Waits until the screen has done all it was asked.
        fn settle(&self) -> Result<()> {
            self.screen.get_input_focus()?.reply()?;
            Ok(())
        }

        fn look(&self, seen: Option<u64>) -> Result<Option<(u64, Vec<u8>)>> {
            let (w, h) = self.size;
            let shown = self
                .screen
                .get_image(ImageFormat::Z_PIXMAP, self.root, 0, 0, w, h, !0)?
                .reply()?
                .data;
            // Nothing here has to hold against a forger.
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            hash.write(&shown);
            let now = hash.finish();
            if seen == Some(now) {
                return Ok(None);
            }
            let mut picture = Vec::new();
            jpeg_encoder::Encoder::new(&mut picture, QUALITY).encode(
                &shown,
                w,
                h,
                jpeg_encoder::ColorType::Bgra,
            )?;
            Ok(Some((now, picture)))
        }

        fn fake(&self, kind: u8, detail: u8, at: (i16, i16)) -> Result<()> {
            self.screen
                .xtest_fake_input(kind, detail, 0, self.root, at.0, at.1, 0)?;
            Ok(())
        }

        fn press(&self, key: u8, with: &[u8]) -> Result<()> {
            for held in with {
                self.fake(KEY_PRESS_EVENT, *held, (0, 0))?;
            }
            self.fake(KEY_PRESS_EVENT, key, (0, 0))?;
            self.fake(KEY_RELEASE_EVENT, key, (0, 0))?;
            for held in with.iter().rev() {
                self.fake(KEY_RELEASE_EVENT, *held, (0, 0))?;
            }
            Ok(())
        }

        fn close_window(&self) -> Result<()> {
            let (w, _) = self
                .found('w' as u32)
                .context("the screen has no such key")?;
            self.press(w, &[self.control, self.shift])?;
            self.settle()
        }

        fn found(&self, symbol: u32) -> Option<(u8, bool)> {
            let found = self.keys.iter().find(|(s, ..)| *s == symbol);
            found.map(|(_, key, shifted)| (*key, *shifted))
        }

        fn point(&self, x: f64, y: f64) -> Result<()> {
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                bail!("that is not on the picture");
            }
            let on = |part: f64, whole: u16| (part * f64::from(whole - 1)).round() as i16;
            let at = (on(x, self.size.0), on(y, self.size.1));
            self.fake(MOTION_NOTIFY_EVENT, 0, at)
        }

        fn button(&self, button: u8) -> Result<()> {
            self.fake(BUTTON_PRESS_EVENT, button, (0, 0))?;
            self.fake(BUTTON_RELEASE_EVENT, button, (0, 0))
        }

        fn act(&mut self, ask: Ask) -> Result<()> {
            match ask {
                Ask::Click { x, y } => {
                    self.point(x, y)?;
                    self.button(1)?;
                }
                Ask::Scroll { x, y, dy } => {
                    self.point(x, y)?;
                    self.turned += dy.clamp(-2000.0, 2000.0) / NOTCH;
                    let whole = self.turned.trunc();
                    self.turned -= whole;
                    for _ in 0..whole.abs() as u32 {
                        self.button(if whole < 0.0 { 4 } else { 5 })?;
                    }
                }
                Ask::Key { key } => {
                    let symbol = match key.as_str() {
                        "Enter" => 0xff0d,
                        "Tab" => 0xff09,
                        "Backspace" => 0xff08,
                        "Escape" => 0xff1b,
                        "End" => 0xff57,
                        "Home" => 0xff50,
                        "ArrowLeft" => LEFT,
                        "ArrowUp" => 0xff52,
                        "ArrowRight" => 0xff53,
                        "ArrowDown" => 0xff54,
                        "Delete" => 0xffff,
                        "SelectAll" => 'a' as u32,
                        _ => bail!("not a key this window takes"),
                    };
                    let (code, _) = self.found(symbol).context("the screen has no such key")?;
                    let with: &[u8] = match key.as_str() {
                        "SelectAll" => &[self.control],
                        _ => &[],
                    };
                    self.press(code, with)?;
                }
                Ask::Back => {
                    let (left, _) = self.found(LEFT).context("the screen has no such key")?;
                    self.press(left, &[self.alt])?;
                }
                Ask::Type { text } => {
                    let text = Wiped(text);
                    let key = |letter| self.found(symbol(letter));
                    let keys = text.0.chars().map(key).collect::<Option<Vec<_>>>();
                    // Which one is not said: it may be a password's.
                    let keys = keys.context(
                        "this window has no key for one of those letters, so nothing was typed",
                    )?;
                    for (key, shifted) in keys {
                        let with: &[u8] = if shifted { &[self.shift] } else { &[] };
                        self.press(key, with)?;
                    }
                }
                Ask::Look { .. } | Ask::End => bail!("that is not something a hand does"),
            }
            self.settle()
        }
    }

    /// What was typed, not left behind in memory.
    struct Wiped(String);

    impl Drop for Wiped {
        fn drop(&mut self) {
            // SAFETY: zeros are valid UTF-8, and nothing reads it again.
            for byte in unsafe { self.0.as_bytes_mut() } {
                // SAFETY: a plain write to a byte that is ours.
                unsafe { std::ptr::write_volatile(byte, 0) };
            }
        }
    }
}
