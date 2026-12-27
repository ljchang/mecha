//! The program inside the browser's wall: the relay, and the browser under
//! it (`BROWSER-DESIGN.md` §12.3, BRM2).
//!
//! **One program, two builds.** On Linux it is this binary, run by `bwrap`
//! as `mecha browser-inside`. On a Mac it is the same source compiled on
//! its own into a static Linux binary in the browser's image
//! (`browser::vm`), so this file may use only [`super::relay`], the
//! standard library, tokio, libc, anyhow and serde: nothing else of
//! mecha-core is in that build.
//!
//! It is told what to do by [`INSIDE_ENV`], which only the wall's own
//! arguments set, and refuses to run without it.

use serde::{Deserialize, Serialize};

/// What the relay inside the wall is told, as JSON. Set by the wall's own
/// arguments and by nothing else.
pub const INSIDE_ENV: &str = "MECHA_BROWSER_INSIDE";

/// The loopback port inside the wall. It is the wall's own loopback, so it
/// collides with nothing outside.
pub const RELAY_PORT: u16 = 3128;

/// The browser's profile, in the wall's own tmpfs.
pub const PROFILE: &str = "/tmp/profile";

/// What the relay inside the wall needs to know.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Inside {
    /// The browser, as the wall sees it.
    pub browser: String,
    pub args: Vec<String>,
    /// Check the VM's start conditions (§12.3, 4 to 6) before the browser
    /// starts, and refuse to start it unless each holds. No default: a
    /// field that went missing would read as "do not check", so it is an
    /// error before any browser starts.
    pub probe: bool,
    /// A directory of spellcheck dictionaries to copy into the profile
    /// before the browser starts. Chrome for Testing downloads its
    /// dictionary whatever its policy says, unless one is already there
    /// (§12.4).
    #[serde(default)]
    pub dictionaries: Option<String>,
}

#[cfg(target_os = "linux")]
pub use imp::*;

/// Everything that runs inside the wall. Linux only: on a Mac, mecha
/// writes [`Inside`] and this half runs in the VM, from the image's build.
#[cfg(target_os = "linux")]
mod imp {
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::process::Stdio;

    use anyhow::{bail, Context, Result};

    use super::super::relay::{Driver, Opener};
    use super::{Inside, INSIDE_ENV, PROFILE, RELAY_PORT};

    /// The audit architecture the filter admits, which is also the only one a
    /// browser runs under.
    pub fn audit_arch() -> Result<u32> {
        if cfg!(target_arch = "x86_64") {
            Ok(0xc000_003e) // AUDIT_ARCH_X86_64
        } else if cfg!(all(target_arch = "aarch64", target_endian = "little")) {
            Ok(0xc000_00b7) // AUDIT_ARCH_AARCH64
        } else {
            bail!(
                "unsupported audit architecture for the browser seccomp filter: {}",
                std::env::consts::ARCH
            )
        }
    }

    /// The VM has no network, but vsock would still reach its host. Apply the
    /// same restriction on Linux, before spawning Chrome. TSYNC includes any
    /// threads Tokio already started. A positive return names a thread that
    /// could not be synchronized and is also a failure.
    ///
    /// `io_uring_setup` is refused too: since Linux 5.19 `IORING_OP_SOCKET`
    /// makes a socket inside the kernel without the `socket` syscall this
    /// filter reads, so a filter that allowed io_uring would deny vsock only to
    /// a caller that did not know the other door. The browser does not use it.
    pub fn install_filter() -> Result<()> {
        use libc::{sock_filter, sock_fprog};
        let arch = audit_arch()?;
        let load = |offset| sock_filter {
            code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
            jt: 0,
            jf: 0,
            k: offset,
        };
        let equal = |value, yes, no| sock_filter {
            code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16,
            jt: yes,
            jf: no,
            k: value,
        };
        let ret = |action| sock_filter {
            code: (libc::BPF_RET | libc::BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: action,
        };
        let mut instructions = [
            load(4), // seccomp_data.arch
            equal(arch, 1, 0),
            ret(libc::SECCOMP_RET_KILL_PROCESS),
            load(0), // seccomp_data.nr
            // x32 shares the x86_64 audit architecture and sets bit 30.
            sock_filter {
                code: (libc::BPF_ALU | libc::BPF_AND | libc::BPF_K) as u16,
                jt: 0,
                jf: 0,
                k: if cfg!(target_arch = "x86_64") {
                    !0x4000_0000
                } else {
                    u32::MAX
                },
            },
            // io_uring makes sockets without passing through `socket`.
            equal(libc::SYS_io_uring_setup as u32, 4, 0),
            equal(libc::SYS_socket as u32, 0, 2),
            load(16), // low word of seccomp_data.args[0], the int domain
            equal(libc::AF_VSOCK as u32, 1, 0),
            ret(libc::SECCOMP_RET_ALLOW),
            ret(libc::SECCOMP_RET_ERRNO | libc::EPERM as u32),
        ];
        let program = sock_fprog {
            len: instructions.len() as u16,
            filter: instructions.as_mut_ptr(),
        };
        // SAFETY: prctl takes integer arguments here. The kernel copies the
        // program and its live array during the synchronous seccomp syscall.
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error()).context("PR_SET_NO_NEW_PRIVS");
            }
            match libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                libc::SECCOMP_FILTER_FLAG_TSYNC,
                &program,
            ) {
                0 => Ok(()),
                -1 => Err(io::Error::last_os_error()).context("installing browser seccomp"),
                tid => bail!("browser seccomp failed to synchronize thread {tid}"),
            }
        }
    }

    /// Whether a socket of `domain` opens here: `None` if it does, else the
    /// error number.
    pub fn socket_refused(domain: i32) -> Option<i32> {
        // SAFETY: socket takes three integers and returns an owned fd on
        // success. Capture errno immediately on failure.
        let fd = unsafe { libc::socket(domain, libc::SOCK_STREAM, 0) };
        if fd == -1 {
            return io::Error::last_os_error().raw_os_error();
        }
        // SAFETY: the successful socket is owned here.
        drop(unsafe { OwnedFd::from_raw_fd(fd) });
        None
    }

    /// Whether an io_uring sets up here: `None` if it does, else the error
    /// number.
    pub fn ring_refused() -> Option<i32> {
        // io_uring_params is 120 bytes; zeroed asks for nothing special.
        let mut params = [0u8; 120];
        // SAFETY: io_uring_setup reads and writes the params buffer we own for
        // the duration of the call, and returns an fd we own.
        let fd = unsafe { libc::syscall(libc::SYS_io_uring_setup, 1u32, params.as_mut_ptr()) };
        if fd < 0 {
            return io::Error::last_os_error().raw_os_error();
        }
        // SAFETY: the successful ring is owned here.
        drop(unsafe { OwnedFd::from_raw_fd(fd as i32) });
        None
    }

    /// Whether a new process can be made in a new user namespace, which is
    /// what Chromium's own sandbox needs. Asked by making one: a child cloned
    /// into its own user namespace that exits at once.
    pub fn user_namespace_opens() -> io::Result<()> {
        let flags = (libc::CLONE_NEWUSER | libc::SIGCHLD) as libc::c_ulong;
        // SAFETY: clone with no stack and no CLONE_VM behaves as fork: the
        // child has its own copy of memory and does nothing but `_exit`, which
        // is async-signal-safe.
        let pid = unsafe { libc::syscall(libc::SYS_clone, flags, 0usize, 0usize, 0usize, 0usize) };
        match pid {
            -1 => Err(io::Error::last_os_error()),
            // SAFETY: in the child, only `_exit`.
            0 => unsafe { libc::_exit(0) },
            pid => {
                let mut status = 0;
                // SAFETY: waits for the child just made, which is ours.
                if unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) } < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
                    Ok(())
                } else {
                    Err(io::Error::other(format!(
                        "the namespaced child ended with status {status}"
                    )))
                }
            }
        }
    }

    /// The network devices this machine has, by name and sorted.
    pub fn network_devices() -> io::Result<Vec<String>> {
        let mut names = std::fs::read_dir("/sys/class/net")?
            .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<Vec<_>>>()?;
        names.sort();
        Ok(names)
    }

    /// The VM's start conditions that only the VM can answer (§12.3, 4 to 6),
    /// asked after the filter is installed, as the browser will run. Each one
    /// that fails refuses the start, by name.
    pub fn probe_vm() -> Result<()> {
        let devices = network_devices().context("start condition 4: listing network devices")?;
        if devices != ["lo"] {
            bail!("start condition 4: the VM has network devices {devices:?}, not only `lo`");
        }
        if socket_refused(libc::AF_VSOCK).is_none() {
            bail!("start condition 5: a vsock socket opened behind the filter");
        }
        if ring_refused().is_none() {
            bail!("start condition 5: an io_uring set up behind the filter");
        }
        user_namespace_opens().map_err(|e| {
            anyhow::anyhow!(
                "start condition 6: no user namespace for Chromium's sandbox ({e}), and on a Mac that layer is never dropped"
            )
        })?;
        Ok(())
    }

    /// Copy every `.bdic` in `from` into the profile's dictionaries.
    fn seed_dictionaries(from: &str) -> Result<()> {
        let to = std::path::Path::new(PROFILE).join("Dictionaries");
        std::fs::create_dir_all(&to).context("making the profile's dictionaries")?;
        for entry in std::fs::read_dir(from).with_context(|| format!("reading {from}"))? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "bdic") {
                let name = path.file_name().context("a dictionary has no name")?;
                std::fs::copy(&path, to.join(name))
                    .with_context(|| format!("copying {}", path.display()))?;
            }
        }
        Ok(())
    }

    /// A pipe whose two ends are clear of descriptors 3 and 4 and closed on
    /// exec. A new pipe is often *already* 3 and 4, and `dup2` of a descriptor
    /// onto itself leaves its close-on-exec flag set, which hands the child
    /// nothing.
    pub fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
        let mut ends = [0i32; 2];
        // SAFETY: `ends` is two ints, as `pipe2` writes.
        if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: both were just returned open by `pipe2` and are owned here.
        let (read, write) =
            unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
        let lift = |fd: OwnedFd| -> io::Result<OwnedFd> {
            // SAFETY: `fd` is open; `F_DUPFD_CLOEXEC` returns a new descriptor
            // at or above 20, owned by the caller.
            let high = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 20) };
            if high < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `high` is the new, open descriptor.
            Ok(unsafe { OwnedFd::from_raw_fd(high) })
        };
        Ok((lift(read)?, lift(write)?))
    }

    fn nonblocking(fd: &OwnedFd) -> io::Result<()> {
        // SAFETY: `fd` is open; these calls read and set its status flags.
        unsafe {
            let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
            if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// The relay, and the browser under it. Runs inside the wall the outside
    /// builds, and only there: it is told what to do by [`INSIDE_ENV`], which
    /// nothing but the wall's arguments sets. Returns the browser's exit code.
    pub async fn run_inside() -> Result<i32> {
        use std::os::fd::AsFd;
        use tokio::net::unix::pipe::{Receiver, Sender};

        let told = std::env::var(INSIDE_ENV)
            .with_context(|| format!("{INSIDE_ENV} is not set: this runs only inside the jail"))?;
        let inside: Inside =
            serde_json::from_str(&told).context("reading the jail's instructions")?;
        install_filter().context("installing the browser AF_VSOCK seccomp filter")?;
        // Before HELLO, so that a refused condition ends the start with its
        // reason on standard error and no browser was ever run.
        if inside.probe {
            probe_vm()?;
        }
        if let Some(from) = &inside.dictionaries {
            seed_dictionaries(from)?;
        }
        let stdin = io::stdin().as_fd().try_clone_to_owned()?;
        let stdout = io::stdout().as_fd().try_clone_to_owned()?;
        nonblocking(&stdin)?;
        nonblocking(&stdout)?;
        let (driver, cdp, mut opener) = Driver::inside(
            // Unchecked, because on Linux a site's service has a socket here
            // and not two pipes (`mecha-vault/src/site/linux.rs`). It is read,
            // written and waited on the same way.
            Receiver::from_owned_fd_unchecked(stdin)?,
            Sender::from_owned_fd_unchecked(stdout)?,
        )
        .await?;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", RELAY_PORT))
            .await
            .context("binding the relay inside the jail")?;

        // Ours to write and the browser's to read (3), and the reverse (4).
        let (calls_read, calls_write) = pipe().context("making the browser's pipe")?;
        let (replies_read, replies_write) = pipe().context("making the browser's pipe")?;
        let (theirs_in, theirs_out) = (calls_read.as_raw_fd(), replies_write.as_raw_fd());

        let mut command = tokio::process::Command::new(&inside.browser);
        command
            .args(&inside.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // SAFETY: only `dup2`, which is async-signal-safe, between fork and
        // exec. Both sources are at or above 20, so neither is its own
        // target, and `dup2` clears close-on-exec on 3 and 4.
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(theirs_in, 3) < 0 || libc::dup2(theirs_out, 4) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("starting {}", inside.browser))?;
        // The child has its copies; these would otherwise hold the pipe
        // open after it is gone.
        drop((calls_read, replies_write));

        nonblocking(&calls_write)?;
        nonblocking(&replies_read)?;
        let to = tokio::net::unix::pipe::Sender::from_owned_fd(calls_write)
            .context("the browser's pipe")?;
        let from = tokio::net::unix::pipe::Receiver::from_owned_fd(replies_read)
            .context("the browser's pipe")?;

        let (mut calls, mut replies) = tokio::io::split(cdp);
        let (mut from, mut to) = (from, to);
        let connections = async {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    // One aborted connection, or a moment without descriptors,
                    // is not a browser that is gone. Asking again at once does
                    // not clear either.
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    continue;
                };
                relay_connection(&mut opener, socket)?;
            }
        };
        // EOF on either debugging pipe means there is no browser left to
        // drive. Do not wait for the other direction, even if it is blocked.
        tokio::select! {
            status = child.wait() => Ok(ended_with(status?)),
            result = driver.run() => { result?; bail!("browser relay stopped") }
            result = connections => result,
            result = tokio::io::copy(&mut calls, &mut to) => { result?; bail!("browser CDP input closed") }
            result = tokio::io::copy(&mut from, &mut replies) => {
                result?;
                // A browser that was asked to close lets go of this first
                // and is still writing its profile. Ending here kills it.
                match tokio::time::timeout(LAST_WRITES, child.wait()).await {
                    Ok(status) => Ok(ended_with(status?)),
                    Err(_) => bail!("browser CDP output closed, and the browser did not end"),
                }
            }
        }
    }

    /// The browser's exit code, with an end that was not its own said on
    /// standard error: its own words go nowhere.
    fn ended_with(status: std::process::ExitStatus) -> i32 {
        if !status.success() {
            eprintln!("the browser ended with {status}");
        }
        status.code().unwrap_or(1)
    }

    /// How long a browser that let go of its pipe has to end by itself.
    const LAST_WRITES: std::time::Duration = std::time::Duration::from_secs(5);
    /// How long an answer may still take once nothing more can be asked.
    const LAST_ANSWER: std::time::Duration = std::time::Duration::from_secs(5);

    /// Both ways until both have ended. Not `copy_bidirectional`, which gives
    /// up on both when either fails: a proxy that answers and hangs up at
    /// once resets the way there while its answer is still on the way back,
    /// and the browser was told of an empty reply where mecha had refused.
    pub async fn carry(
        socket: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin),
        stream: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin),
    ) {
        use tokio::io::{copy, split, AsyncWriteExt};
        let (mut from_browser, mut to_browser) = split(socket);
        let (mut from_proxy, mut to_proxy) = split(stream);
        let there = async {
            copy(&mut from_browser, &mut to_proxy).await?;
            to_proxy.shutdown().await
        };
        let back = async {
            copy(&mut from_proxy, &mut to_browser).await?;
            to_browser.shutdown().await
        };
        tokio::pin!(there, back);
        tokio::select! {
            asked = &mut there => match asked {
                Ok(()) => { let _ = back.await; }
                // Only what is already on its way: with the browser or the
                // proxy gone, an upstream that says nothing would keep this
                // connection's place for ever.
                Err(_) => { let _ = tokio::time::timeout(LAST_ANSWER, back).await; }
            },
            // A browser that takes no more has nothing more to ask either.
            done = &mut back => if done.is_ok() { let _ = there.await; },
        }
    }

    pub fn relay_connection(
        opener: &mut Opener,
        mut socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    ) -> io::Result<()> {
        let mut stream = match opener.open() {
            Ok(stream) => stream,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        };
        tokio::spawn(async move {
            carry(&mut socket, &mut stream).await;
        });
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod carry_tests {
    use std::io::{self, ErrorKind};
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

    /// A stream whose peer answered and reset it: what was delivered is
    /// still to be read, and nothing more can be sent.
    struct AnsweredAndReset(&'static [u8]);

    impl AsyncRead for AnsweredAndReset {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            if self.0.is_empty() {
                return Poll::Ready(Err(ErrorKind::ConnectionReset.into()));
            }
            buf.put_slice(self.0);
            self.0 = &[];
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for AnsweredAndReset {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Err(ErrorKind::ConnectionReset.into()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Err(ErrorKind::ConnectionReset.into()))
        }
    }

    /// Gone for writing, and never says or closes anything.
    struct Silent;

    impl AsyncRead for Silent {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for Silent {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Err(ErrorKind::ConnectionReset.into()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn a_connection_nobody_can_ask_on_is_not_kept_for_an_upstream_that_is_silent() {
        let (mut browser, mut socket) = tokio::io::duplex(1024);
        browser.write_all(b"more").await.unwrap();
        let mut silent = Silent;
        let carried = super::imp::carry(&mut socket, &mut silent);
        let limit = std::time::Duration::from_secs(20);
        assert!(tokio::time::timeout(limit, carried).await.is_ok());
    }

    #[tokio::test]
    async fn an_answer_is_not_lost_to_the_reset_behind_it() {
        let (mut browser, mut socket) = tokio::io::duplex(1024);
        browser.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
        let mut stream = AnsweredAndReset(b"HTTP/1.1 403 Forbidden\r\n\r\n");
        super::imp::carry(&mut socket, &mut stream).await;
        drop(socket);
        let mut said = String::new();
        browser.read_to_string(&mut said).await.unwrap();
        assert!(said.starts_with("HTTP/1.1 403"), "{said:?}");
    }
}
