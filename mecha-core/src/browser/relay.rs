//! The only transport across the browser wall. Both ends send HELLO first.
//! Stream 1 carries CDP. Only the inside opens streams (2 and up), each for
//! one proxy connection. The reader never waits for a stream to drain. A
//! single writer visits ready streams in turn, one frame per visit.
//! By design, the session ends when `retired` reaches 1,048,576 stream IDs.
//!
//! Stream 0 DATA is reserved for downloads. Version 1 refuses all such
//! messages. When implemented, refuse an offer over the cap early, but
//! enforce the cap on **bytes received**. The offered size is untrusted.
//! Count the accepted stream and at the cap RESET it, delete the partial
//! file and refuse the download.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{self, ErrorKind};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::Notify;

/// Inside to outside. u32 offer, u64 size, u16 name_len, UTF-8 base name.
/// The outside must reject '/' and NUL. All fields are big-endian.
pub const DOWNLOAD_OFFER: u8 = 0x01;
/// Outside to inside. u32 offer. Inside then opens a fresh stream for the
/// file, sends DATA and ends it with EOF.
pub const DOWNLOAD_ACCEPT: u8 = 0x02;
/// Outside to inside. u32 offer, u16 reason_len, reason bytes.
pub const DOWNLOAD_REFUSE: u8 = 0x03;

const HELLO: u8 = 0;
const OPEN: u8 = 1;
const DATA: u8 = 2;
const EOF: u8 = 3;
const RESET: u8 = 4;
const WINDOW: u8 = 5;
const MAGIC: &[u8] = b"MECHA-RELAY";
const VERSION: u16 = 1;
const CDP: u32 = 1;
const MAX_PAYLOAD: usize = 65536;
const CREDIT: usize = 256 * 1024;
// Bound even an untrusted peer opening streams without sending a byte.
// Leave room above the proxy's 96 seats for its Busy responses.
pub(super) const MAX_LIVE: usize = 128;
const MAX_IDS: usize = 1 << 20;

fn invalid(why: &str) -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        format!("browser relay protocol error: {why}"),
    )
}

#[derive(Debug, PartialEq)]
struct Frame {
    id: u32,
    kind: u8,
    body: Vec<u8>,
}

impl Frame {
    async fn read(r: &mut (impl AsyncRead + Unpin)) -> io::Result<Self> {
        let mut header = [0; 9];
        r.read_exact(&mut header).await?;
        let id = u32::from_be_bytes(header[..4].try_into().unwrap());
        let kind = header[4];
        let len = u32::from_be_bytes(header[5..].try_into().unwrap()) as usize;
        if len > MAX_PAYLOAD {
            return Err(invalid("oversize frame"));
        }
        match kind {
            OPEN | EOF | RESET if len != 0 => return Err(invalid("unexpected payload")),
            WINDOW if len != 4 => return Err(invalid("malformed WINDOW")),
            HELLO | OPEN | DATA | EOF | RESET | WINDOW => {}
            _ => return Err(invalid("unknown kind")),
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).await?;
        Ok(Self { id, kind, body })
    }

    async fn write(&self, w: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
        let mut header = [0; 9];
        header[..4].copy_from_slice(&self.id.to_be_bytes());
        header[4] = self.kind;
        header[5..].copy_from_slice(&(self.body.len() as u32).to_be_bytes());
        w.write_all(&header).await?;
        w.write_all(&self.body).await?;
        w.flush().await
    }
}

/// How long either side waits for the other's HELLO, unless told
/// otherwise ([`Driver::outside_within`]).
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

async fn hello(
    r: &mut (impl AsyncRead + Unpin),
    w: &mut (impl AsyncWrite + Unpin),
    limit: Duration,
) -> io::Result<()> {
    let ours = Frame {
        id: 0,
        kind: HELLO,
        body: [MAGIC, &VERSION.to_be_bytes()].concat(),
    };
    let exchange = async {
        let (_, peer) = tokio::try_join!(ours.write(w), Frame::read(r))?;
        if peer.id != 0
            || peer.kind != HELLO
            || peer.body.len() != ours.body.len()
            || !peer.body.starts_with(MAGIC)
        {
            return Err(invalid("missing or invalid HELLO"));
        }
        if peer.body != ours.body {
            return Err(invalid("HELLO version mismatch"));
        }
        Ok(())
    };
    tokio::time::timeout(limit, exchange)
        .await
        .map_err(|_| invalid("HELLO timed out"))?
        .map_err(|e| io::Error::new(e.kind(), format!("browser relay HELLO failed: {e}")))
}

// Keep the two wire counters even for a local RESET. A frame already on
// the pipe can cross that RESET. It must still fit the last granted window,
// but must never reach a reader or bring down an unrelated connection.
struct Credit {
    receive: usize,
    send: usize,
    received_eof: bool,
}

impl Default for Credit {
    fn default() -> Self {
        Self {
            receive: CREDIT,
            send: CREDIT,
            received_eof: false,
        }
    }
}

#[derive(Default)]
struct Channel {
    credit: Credit,
    input: VecDeque<u8>,
    output: Vec<u8>,
    reader: Option<Waker>,
    writer: Option<Waker>,
    opening: bool,
    closing: bool,
    sent_eof: bool,
    dropped: bool,
}

fn wake(w: &mut Option<Waker>) {
    if let Some(w) = w.take() {
        w.wake();
    }
}

impl Channel {
    fn finished(&self) -> bool {
        self.dropped && self.sent_eof && self.credit.received_eof
    }

    fn wake_both(&mut self) {
        wake(&mut self.reader);
        wake(&mut self.writer);
    }

    fn next(&mut self, id: u32) -> Option<Frame> {
        let empty = |kind| Frame {
            id,
            kind,
            body: Vec::new(),
        };
        if self.opening {
            self.opening = false;
            return Some(empty(OPEN));
        }
        // After shutdown, send the reply and EOF first. A peer still
        // uploading needs RESET since nobody will return its credit.
        if self.dropped && (!self.closing || (self.sent_eof && !self.credit.received_eof)) {
            return Some(empty(RESET));
        }
        // Only bytes consumed by AsyncRead can be returned. Coalesce tiny
        // reads so neither direction needs a queue of WINDOW frames.
        let grant = CREDIT - self.credit.receive - self.input.len();
        if grant > 0 && !self.credit.received_eof && !self.dropped {
            self.credit.receive += grant;
            return Some(Frame {
                id,
                kind: WINDOW,
                body: (grant as u32).to_be_bytes().to_vec(),
            });
        }
        if !self.output.is_empty() {
            let body = std::mem::take(&mut self.output);
            self.credit.send -= body.len();
            wake(&mut self.writer);
            return Some(Frame {
                id,
                kind: DATA,
                body,
            });
        }
        if self.closing && !self.sent_eof {
            self.sent_eof = true;
            wake(&mut self.writer);
            return Some(empty(EOF));
        }
        None
    }
}

#[derive(Default)]
struct State {
    live: BTreeMap<u32, Channel>,
    // A peer RESET frees the slot immediately. Only bytes already delivered
    // (at most one window per handle) survive until read or dropped.
    reset_input: HashMap<u32, VecDeque<u8>>,
    // None means peer RESET. Otherwise retain only counters to validate
    // crossing frames. Even after both EOFs a WINDOW may be in flight.
    // Identifiers are never recycled.
    retired: HashMap<u32, Option<Credit>>,
    last: u32,
    failure: Option<String>,
}

impl State {
    fn insert(&mut self, id: u32, opening: bool) -> io::Result<()> {
        if id <= CDP || self.live.contains_key(&id) || self.retired.contains_key(&id) {
            return Err(invalid("reserved or reused stream id"));
        }
        if self.retired.len() >= MAX_IDS {
            return Err(invalid("retired stream limit exceeded"));
        }
        if self.live.len() >= MAX_LIVE {
            // A local caller can refuse just this socket. A peer that
            // exceeds the limit is still a protocol error.
            if opening {
                return Err(io::Error::new(
                    ErrorKind::WouldBlock,
                    "stream limit exceeded",
                ));
            }
            return Err(invalid("stream limit exceeded"));
        }
        self.live.insert(
            id,
            Channel {
                opening,
                ..Channel::default()
            },
        );
        Ok(())
    }

    fn get(&mut self, id: u32) -> io::Result<&mut Channel> {
        self.live.get_mut(&id).ok_or_else(|| {
            io::Error::new(
                ErrorKind::ConnectionReset,
                self.failure
                    .as_deref()
                    .unwrap_or("browser relay stream reset")
                    .to_owned(),
            )
        })
    }

    fn retire(&mut self, id: u32) {
        let c = self.live.remove(&id).unwrap();
        self.retired.insert(id, Some(c.credit));
    }

    fn next(&mut self) -> Option<Frame> {
        use std::ops::Bound::{Excluded, Unbounded};
        // Round robin, including when the peer chooses sparse stream ids.
        let frame = self
            .live
            .range_mut((Excluded(self.last), Unbounded))
            .find_map(|(&id, c)| c.next(id))
            .or_else(|| {
                self.live
                    .range_mut(..=self.last)
                    .find_map(|(&id, c)| c.next(id))
            })?;
        self.last = frame.id;
        if frame.kind == RESET || self.live[&frame.id].finished() {
            self.retire(frame.id);
        }
        Some(frame)
    }

    fn receive(&mut self, frame: Frame) -> io::Result<()> {
        let Frame { id, kind, body } = frame;
        let mut channel = self.live.get_mut(&id);
        let credit = match &mut channel {
            Some(c) if !c.opening => &mut c.credit,
            _ => self
                .retired
                .get_mut(&id)
                .and_then(Option::as_mut)
                .ok_or_else(|| invalid("unknown or closed stream"))?,
        };
        match kind {
            DATA if !credit.received_eof => {
                credit.receive = credit
                    .receive
                    .checked_sub(body.len())
                    .ok_or_else(|| invalid("DATA beyond credit"))?;
                if let Some(c) = channel {
                    c.input.extend(body);
                    wake(&mut c.reader);
                }
            }
            WINDOW => {
                let grant = u32::from_be_bytes(body.try_into().unwrap()) as usize;
                if grant == 0 || grant > CREDIT - credit.send {
                    return Err(invalid("invalid WINDOW credit"));
                }
                credit.send += grant;
                if let Some(c) = channel {
                    wake(&mut c.writer);
                }
            }
            EOF if !credit.received_eof => {
                credit.received_eof = true;
                if let Some(c) = channel {
                    wake(&mut c.reader);
                    // The peer's EOF can beat a pending RESET after drop.
                    if c.finished() {
                        self.retire(id);
                    }
                }
            }
            RESET => {
                if let Some(mut c) = self.live.remove(&id) {
                    c.wake_both();
                    if !c.dropped && !c.input.is_empty() {
                        self.reset_input.insert(id, c.input);
                    }
                }
                self.retired.insert(id, None);
            }
            _ => return Err(invalid("frame in wrong stream state")),
        }
        Ok(())
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    ready: Notify,
}

/// A byte stream. Shutdown sends a half-close after the last write. Drop
/// without shutdown aborts this stream only.
pub struct Stream {
    shared: Arc<Shared>,
    id: u32,
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let mut state = self.shared.state.lock().unwrap();
        if let Some(input) = state.reset_input.get_mut(&self.id) {
            read_input(input, buf);
            if input.is_empty() {
                state.reset_input.remove(&self.id);
            }
            return Poll::Ready(Ok(()));
        }
        let c = state.get(self.id)?;
        if !c.input.is_empty() && buf.remaining() > 0 {
            read_input(&mut c.input, buf);
            self.shared.ready.notify_one();
        } else if !c.credit.received_eof && buf.remaining() > 0 {
            c.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        Poll::Ready(Ok(()))
    }
}

fn read_input(input: &mut VecDeque<u8>, buf: &mut ReadBuf<'_>) {
    let bytes = input.as_slices().0;
    let n = buf.remaining().min(bytes.len());
    buf.put_slice(&bytes[..n]);
    input.drain(..n);
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut state = self.shared.state.lock().unwrap();
        let c = state.get(self.id)?;
        if c.closing {
            return Poll::Ready(Err(ErrorKind::BrokenPipe.into()));
        }
        let n = buf
            .len()
            .min(MAX_PAYLOAD.min(c.credit.send) - c.output.len());
        if n == 0 && !buf.is_empty() {
            c.writer = Some(cx.waker().clone());
            return Poll::Pending;
        }
        c.output.extend_from_slice(&buf[..n]);
        self.shared.ready.notify_one();
        Poll::Ready(Ok(n))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut state = self.shared.state.lock().unwrap();
        let c = state.get(self.id)?;
        if c.output.is_empty() {
            return Poll::Ready(Ok(()));
        }
        c.writer = Some(cx.waker().clone());
        Poll::Pending
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut state = self.shared.state.lock().unwrap();
        let c = state.get(self.id)?;
        if c.sent_eof {
            return Poll::Ready(Ok(()));
        }
        c.closing = true;
        c.writer = Some(cx.waker().clone());
        self.shared.ready.notify_one();
        Poll::Pending
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap();
        if let Some(c) = state.live.get_mut(&self.id) {
            c.dropped = true;
            if c.finished() {
                state.retire(self.id);
            }
            self.shared.ready.notify_one();
        } else {
            state.reset_input.remove(&self.id);
        }
    }
}

/// Only the inside gets this handle.
pub struct Opener {
    shared: Arc<Shared>,
    next: u32,
}

impl Opener {
    pub fn open(&mut self) -> io::Result<Stream> {
        let id = self.next;
        let next = id
            .checked_add(1)
            .ok_or_else(|| invalid("stream ids exhausted"))?;
        let mut state = self.shared.state.lock().unwrap();
        if let Some(why) = &state.failure {
            return Err(io::Error::new(ErrorKind::ConnectionReset, why.clone()));
        }
        state.insert(id, true)?;
        self.next = next;
        self.shared.ready.notify_one();
        Ok(Stream {
            shared: self.shared.clone(),
            id,
        })
    }
}

/// Drive both directions for the lifetime of the wall. Dropping this also
/// wakes every blocked reader and writer, including CDP.
pub struct Driver<R, W> {
    r: R,
    w: W,
    shared: Arc<Shared>,
    accept: Option<Box<dyn Fn(Stream) + Send + Sync>>,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Driver<R, W> {
    async fn start(mut r: R, mut w: W, limit: Duration) -> io::Result<(Self, Stream)> {
        hello(&mut r, &mut w, limit).await?;
        let shared = Arc::new(Shared::default());
        shared
            .state
            .lock()
            .unwrap()
            .live
            .insert(CDP, Channel::default());
        let cdp = Stream {
            shared: shared.clone(),
            id: CDP,
        };
        Ok((
            Self {
                r,
                w,
                shared,
                accept: None,
            },
            cdp,
        ))
    }

    /// The callback hands each OPEN straight to the vetting proxy. It must
    /// spawn the handler and return immediately.
    pub async fn outside(
        r: R,
        w: W,
        accept: impl Fn(Stream) + Send + Sync + 'static,
    ) -> io::Result<(Self, Stream)> {
        Self::outside_within(r, w, HELLO_TIMEOUT, accept).await
    }

    /// [`Self::outside`], waiting up to `limit` for the inside's HELLO.
    /// The outside's wait starts when it starts the wall, so a wall that
    /// boots first (a Mac's VM, `super::vm::BOOT_TIMEOUT`) waits for its
    /// boot too.
    pub async fn outside_within(
        r: R,
        w: W,
        limit: Duration,
        accept: impl Fn(Stream) + Send + Sync + 'static,
    ) -> io::Result<(Self, Stream)> {
        let (mut driver, cdp) = Self::start(r, w, limit).await?;
        driver.accept = Some(Box::new(accept));
        Ok((driver, cdp))
    }

    pub async fn inside(r: R, w: W) -> io::Result<(Self, Stream, Opener)> {
        let (driver, cdp) = Self::start(r, w, HELLO_TIMEOUT).await?;
        let opener = Opener {
            shared: driver.shared.clone(),
            next: 2,
        };
        Ok((driver, cdp, opener))
    }

    pub async fn run(mut self) -> io::Result<()> {
        let read = async {
            loop {
                let f = Frame::read(&mut self.r).await?;
                if f.id == 0 {
                    return Err(invalid(match (f.kind, f.body.first()) {
                        (DATA, Some(&DOWNLOAD_OFFER | &DOWNLOAD_ACCEPT | &DOWNLOAD_REFUSE)) => {
                            "downloads unsupported in version 1"
                        }
                        _ => "invalid control frame",
                    }));
                }
                if f.kind == OPEN {
                    let accept = self
                        .accept
                        .as_ref()
                        .ok_or_else(|| invalid("outside initiated OPEN"))?;
                    self.shared.state.lock().unwrap().insert(f.id, false)?;
                    accept(Stream {
                        shared: self.shared.clone(),
                        id: f.id,
                    });
                } else {
                    self.shared.state.lock().unwrap().receive(f)?;
                }
            }
        };
        let write = async {
            loop {
                let frame = self.shared.state.lock().unwrap().next();
                match frame {
                    Some(f) => f.write(&mut self.w).await?,
                    None => self.shared.ready.notified().await,
                }
            }
        };
        let result: io::Result<()> = tokio::select! { r = read => r, w = write => w };
        if let Err(e) = &result {
            self.shared.state.lock().unwrap().failure = Some(format!("browser relay failed: {e}"));
        }
        result
    }
}

impl<R, W> Drop for Driver<R, W> {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap();
        state
            .failure
            .get_or_insert_with(|| "browser relay stopped".into());
        for c in state.live.values_mut() {
            c.wake_both();
        }
        state.live.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::cdp::Cdp;
    use tokio::io::{duplex, split};
    use tokio::time::timeout;

    const GREETING: &[u8] = b"\0\0\0\0\0\0\0\0\x0dMECHA-RELAY\0\x01";
    const LIMIT: Duration = Duration::from_secs(3);

    fn frame(id: u32, kind: u8, bytes: &[u8]) -> Frame {
        Frame {
            id,
            kind,
            body: bytes.to_vec(),
        }
    }

    #[tokio::test]
    async fn codec_round_trip() {
        let mut bytes = Vec::new();
        let data = frame(0x12345678, DATA, &vec![0xab; 65536]);
        data.write(&mut bytes).await.unwrap();
        assert_eq!(&bytes[..9], &[0x12, 0x34, 0x56, 0x78, 2, 0, 1, 0, 0]);
        assert_eq!(Frame::read(&mut bytes.as_slice()).await.unwrap(), data);
        for (number, kind) in [HELLO, OPEN, DATA, EOF, RESET, WINDOW]
            .into_iter()
            .enumerate()
        {
            assert_eq!(number as u8, kind);
        }
    }

    #[tokio::test]
    async fn hello_is_mandatory_in_both_directions() {
        let mut ours = Vec::new();
        let mut peer = GREETING;
        hello(&mut peer, &mut ours, HELLO_TIMEOUT).await.unwrap();
        assert_eq!(ours, GREETING);
        for (at, why) in [
            (3, "invalid HELLO"),
            (4, "invalid HELLO"),
            (9, "invalid HELLO"),
            (21, "version mismatch"),
        ] {
            let mut bad = GREETING.to_vec();
            bad[at] ^= 2;
            let err = hello(&mut bad.as_slice(), &mut Vec::new(), HELLO_TIMEOUT)
                .await
                .unwrap_err();
            assert!(err.to_string().contains(why), "{err}");
        }
        let err = hello(&mut tokio::io::empty(), &mut Vec::new(), HELLO_TIMEOUT)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("HELLO"));
    }

    // Check the actual driver shuts down, including a blocked CDP reader.
    async fn rejects(inside: bool, frames: &[Frame], why: &str) {
        let mut bytes = GREETING.to_vec();
        for f in frames {
            f.write(&mut bytes).await.unwrap();
        }
        let r = bytes.as_slice();
        let (driver, mut cdp) = if inside {
            let (d, c, _) = Driver::inside(r, tokio::io::sink()).await.unwrap();
            (d, c)
        } else {
            // Hold OPEN streams without draining a byte.
            let held = Mutex::new(Vec::new());
            Driver::outside(r, tokio::io::sink(), move |s| held.lock().unwrap().push(s))
                .await
                .unwrap()
        };
        let err = driver.run().await.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
        assert!(err.to_string().contains(why), "{err}");
        assert_eq!(
            cdp.read_u8().await.unwrap_err().kind(),
            ErrorKind::ConnectionReset
        );
    }

    #[tokio::test]
    async fn invalid_frames_end_the_session() {
        let open = frame(2, OPEN, &[]);
        rejects(false, &[frame(1, DATA, &vec![0; 65537])], "oversize").await;
        rejects(false, &[frame(1, 6, &[])], "unknown kind").await;
        rejects(true, &[frame(2, OPEN, &[])], "outside initiated").await;
        rejects(false, &[frame(1, OPEN, &[])], "reserved").await;
        rejects(
            false,
            &[frame(2, OPEN, &[]), frame(2, RESET, &[]), open],
            "reused",
        )
        .await;
        rejects(false, &[frame(2, DATA, b"x")], "unknown").await;
        rejects(
            false,
            &[frame(1, EOF, &[]), frame(1, DATA, b"x")],
            "wrong stream state",
        )
        .await;
        rejects(false, &[frame(1, RESET, &[]), frame(1, EOF, &[])], "closed").await;
        rejects(false, &[frame(1, EOF, b"x")], "unexpected payload").await;
        rejects(false, &[frame(1, WINDOW, &[1])], "malformed WINDOW").await;
        rejects(
            false,
            &[frame(1, WINDOW, &1u32.to_be_bytes())],
            "invalid WINDOW",
        )
        .await;
        rejects(false, &[frame(0, HELLO, &[])], "control").await;
        for body in [&[][..], &[4], &[0xff]] {
            rejects(false, &[frame(0, DATA, body)], "control").await;
        }
        for kind in [1, 2, 3] {
            rejects(false, &[frame(0, DATA, &[kind])], "unsupported").await;
        }
    }

    #[tokio::test]
    async fn excess_data_is_fatal_even_on_cdp() {
        for id in [1, 2] {
            let mut frames = Vec::new();
            if id == 2 {
                frames.push(frame(id, OPEN, &[]));
            }
            for _ in 0..4 {
                frames.push(frame(id, DATA, &vec![42; 65536]));
            }
            frames.push(frame(id, DATA, b"!"));
            rejects(false, &frames, "beyond credit").await;
        }
    }

    async fn relay(
        capacity: usize,
        accept: impl Fn(Stream) + Send + Sync + 'static,
    ) -> (Opener, Stream, Stream) {
        let (a, b) = duplex(capacity);
        let (ar, aw) = split(a);
        let (br, bw) = split(b);
        let ((inside, first, open), (outside, second)) =
            tokio::try_join!(Driver::inside(ar, aw), Driver::outside(br, bw, accept)).unwrap();
        tokio::spawn(inside.run());
        tokio::spawn(outside.run());
        (open, first, second)
    }

    #[test]
    fn drop_during_shutdown_drains_output_before_deciding_on_reset() {
        for peer_eof in [false, true] {
            let mut state = State::default();
            state.insert(2, false).unwrap();
            let c = state.get(2).unwrap();
            c.output.extend_from_slice(b"reply");
            c.closing = true;
            c.dropped = true;
            assert_eq!(state.next(), Some(frame(2, DATA, b"reply")));
            assert_eq!(state.next(), Some(frame(2, EOF, &[])));
            if peer_eof {
                state.receive(frame(2, EOF, &[])).unwrap();
            } else {
                assert_eq!(state.next(), Some(frame(2, RESET, &[])));
                // In-flight DATA can still cross our RESET.
                state.receive(frame(2, DATA, b"body")).unwrap();
            }
            assert!(state.live.is_empty());
            assert_eq!(state.next(), None);
        }
    }

    #[tokio::test]
    async fn shutdown_with_unread_body_resets_blocked_write_but_keeps_reply() {
        timeout(LIMIT, async {
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            let (mut open, _a, _b) = relay(503, move |s| tx.try_send(s).unwrap()).await;
            let mut client = open.open().unwrap();
            let mut peer = rx.recv().await.unwrap();
            client.write_all(&vec![0; CREDIT]).await.unwrap();
            client.flush().await.unwrap();
            let mut write = Box::pin(client.write_u8(1));
            assert!(futures::poll!(&mut write).is_pending());

            peer.write_all(b"refused").await.unwrap();
            peer.shutdown().await.unwrap();
            drop(peer);
            assert_eq!(write.await.unwrap_err().kind(), ErrorKind::ConnectionReset);
            assert_eq!(
                client.flush().await.unwrap_err().kind(),
                ErrorKind::ConnectionReset
            );
            assert_eq!(
                client.shutdown().await.unwrap_err().kind(),
                ErrorKind::ConnectionReset
            );

            // Wait for RESET before reading so it cannot race the assertion.
            let mut reply = Vec::new();
            let err = client.read_to_end(&mut reply).await.unwrap_err();
            assert_eq!(reply, b"refused");
            assert_eq!(err.kind(), ErrorKind::ConnectionReset);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn refusals_release_slots_even_while_clients_hold_their_handles() {
        timeout(LIMIT, async {
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            let (mut open, _a, _b) = relay(MAX_PAYLOAD, move |s| tx.try_send(s).unwrap()).await;
            let body = vec![0; CREDIT];
            let mut held = Vec::new();
            for _ in 0..200 {
                let mut client = open.open().unwrap();
                let mut peer = rx.recv().await.unwrap();
                client.write_all(&body).await.unwrap();
                client.flush().await.unwrap();
                assert!(futures::poll!(Box::pin(client.write_u8(1))).is_pending());
                peer.write_all(b"no").await.unwrap();
                peer.shutdown().await.unwrap();
                drop(peer);
                // Leave a byte buffered and keep the handle alive. Dropping it
                // here would let the client abort and hide a leaked slot.
                assert_eq!(client.read_u8().await.unwrap(), b'n');
                held.push(client);
            }
            open.open().unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn refused_post_over_the_relay_returns_403_and_releases_the_slot() {
        use super::super::proxy::{Policy, Proxy, Reason};
        use tokio_util::sync::CancellationToken;

        timeout(LIMIT, async {
            let proxy = Arc::new(Proxy::new(Policy::new(&[], &[]), CancellationToken::new()));
            let handler = proxy.clone();
            let (mut open, _a, _b) = relay(503, move |s| handler.serve(s)).await;
            let mut client = open.open().unwrap();
            let body = vec![0; 2 * CREDIT];
            let head = format!(
                "POST http://127.0.0.1/ HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            client.write_all(head.as_bytes()).await.unwrap();
            let err = client.write_all(&body).await.unwrap_err();
            assert_eq!(err.kind(), ErrorKind::ConnectionReset);
            let mut reply = Vec::new();
            let err = client.read_to_end(&mut reply).await.unwrap_err();
            assert!(reply.starts_with(b"HTTP/1.1 403 Forbidden\r\n"));
            assert_eq!(err.kind(), ErrorKind::ConnectionReset);
            assert_eq!(proxy.refusals()[0].reason, Reason::Internal);
            assert!(!open
                .shared
                .state
                .lock()
                .unwrap()
                .live
                .contains_key(&client.id));
            open.open().unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn stalled_stream_does_not_block_cdp_or_other_streams() {
        timeout(LIMIT, async {
            // Even the pipe is much smaller than one frame.
            let (tx, mut rx) = tokio::sync::mpsc::channel(4);
            let (mut open, mut first, mut second) =
                relay(503, move |s| tx.try_send(s).unwrap()).await;
            let mut stalled = open.open().unwrap();
            let mut unread = rx.recv().await.unwrap();
            stalled.write_all(&vec![1; 256 * 1024]).await.unwrap();
            stalled.flush().await.unwrap();
            assert!(futures::poll!(Box::pin(stalled.write_u8(2))).is_pending());

            // Drive CDP beyond one window in reverse, requiring grants.
            let payload = vec![0x31; 3 * CREDIT];
            let mut got = vec![0; payload.len()];
            tokio::try_join!(second.write_all(&payload), first.read_exact(&mut got)).unwrap();
            assert_eq!(got, payload);
            let mut other = open.open().unwrap();
            let mut peer = rx.recv().await.unwrap();
            other.write_all(b"request").await.unwrap();
            other.shutdown().await.unwrap();
            let mut req = Vec::new();
            peer.read_to_end(&mut req).await.unwrap();
            assert_eq!(req, b"request");
            peer.write_all(b"answer").await.unwrap();
            peer.shutdown().await.unwrap();
            let mut answer = Vec::new();
            other.read_to_end(&mut answer).await.unwrap();
            assert_eq!(answer, b"answer");

            assert_eq!(unread.read_u8().await.unwrap(), 1);
            stalled.write_u8(3).await.unwrap();
            drop(unread);
            assert_eq!(
                stalled.read_u8().await.unwrap_err().kind(),
                ErrorKind::ConnectionReset
            );
            first.write_u8(9).await.unwrap();
            assert_eq!(second.read_u8().await.unwrap(), 9);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn pipe_death_resets_all_streams_and_refuses_pending_and_future_calls() {
        for write_failure in [false, true] {
            timeout(LIMIT, async {
                let (mut sender, r) = duplex(1024);
                let (w, mut receiver) = duplex(1024);
                sender.write_all(GREETING).await.unwrap();
                let (tx, mut rx) = tokio::sync::mpsc::channel(2);
                let (driver, stream) = Driver::outside(r, w, move |s| tx.try_send(s).unwrap())
                    .await
                    .unwrap();
                let task = tokio::spawn(driver.run());
                let (read, write) = split(stream);
                let cdp = Arc::new(Cdp::over(read, write));
                Frame::read(&mut receiver).await.unwrap();
                for id in [2, 3] {
                    frame(id, OPEN, &[]).write(&mut sender).await.unwrap();
                }
                let mut a = rx.recv().await.unwrap();
                let mut b = rx.recv().await.unwrap();
                let call = |cdp: Arc<Cdp>| async move {
                    let err = cdp
                        .call(None, "Browser.getVersion", serde_json::json!({}))
                        .await
                        .unwrap_err();
                    assert!(err.to_string().contains("browser relay"), "{err}");
                };
                let pending = tokio::spawn(call(cdp.clone()));
                assert_eq!(Frame::read(&mut receiver).await.unwrap().id, CDP);
                if write_failure {
                    drop(receiver);
                    b.write_u8(7).await.unwrap();
                } else {
                    drop(sender);
                }
                assert!(task.await.unwrap().is_err());
                pending.await.unwrap();
                call(cdp).await;
                assert_eq!(
                    a.read_u8().await.unwrap_err().kind(),
                    ErrorKind::ConnectionReset
                );
                assert_eq!(
                    b.write_u8(1).await.unwrap_err().kind(),
                    ErrorKind::ConnectionReset
                );
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn relay_connections_reach_the_real_proxy() {
        use super::super::proxy::{Policy, Proxy, Reason};
        use tokio_util::sync::CancellationToken;

        timeout(LIMIT, async {
            let proxy = Arc::new(Proxy::new(Policy::new(&[], &[]), CancellationToken::new()));
            let handler = proxy.clone();
            let (mut open, _a, _b) = relay(53, move |s| handler.serve(s)).await;
            let mut request = open.open().unwrap();
            request
                .write_all(b"CONNECT 127.0.0.1:8080 HTTP/1.1\r\n\r\n")
                .await
                .unwrap();
            // A complete request gets a clean EOF. The POST test above
            // covers the refusal while the client is still writing.
            request.shutdown().await.unwrap();
            let mut reply = String::new();
            request.read_to_string(&mut reply).await.unwrap();
            assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
            assert_eq!(proxy.refusals()[0].reason, Reason::Internal);
        })
        .await
        .unwrap();
    }
}
