//! The first program in a site's VM on a Mac (docs/SITE-SESSIONS-DESIGN.md
//! §3), built by `disk/Containerfile` as a static Linux binary beside the
//! same `relay` and `inside` the open browser's image compiles.
//!
//! As the first process it mounts the disks, says it is ready, takes the
//! vault's instructions, and starts itself again as `nobody` with no
//! capability, which is what runs the browser. It carries bytes between the
//! VM's console and that child, and when the child ends it writes the
//! site's disk out and powers the VM off.
//!
//! Told `unpack <bytes>` it starts no browser. The second disk is then a
//! build of Chrome as Google ships it, a zip of that many bytes, and the
//! third is an empty disk that it is unpacked onto. A zip nobody has run
//! yet is read here, where there is no network and nothing of a site's.

#![allow(dead_code)]

mod inside;
mod relay;
mod screen;

use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

/// `mecha-vault/src/site/mod.rs`'s, which waits for it.
const READY: &[u8] = b"MECHA-SITE-READY\n";
/// The vault's instructions are Chrome's flags and four small fields.
const MAX_TOLD: usize = 64 * 1024;
const NOBODY: u32 = 65534;
const BROWSER_DISK: &str = "/opt/chrome";
/// Where Chrome reads its policy, and the one a sign-in window has instead.
const POLICY: &str = "/etc/opt/chrome_for_testing/policies/managed";
const WINDOW_POLICY: &str = "/usr/local/lib/mecha-vault-window/policy";
/// Said once the unpacked disk has been written out and let go.
const UNPACKED: &[u8] = b"MECHA-SITE-UNPACKED\n";

fn main() {
    if std::env::args().nth(1).as_deref() == Some("browser") {
        let ran = tokio::runtime::Runtime::new()
            .map_err(anyhow::Error::from)
            .and_then(|rt| match screen::told()? {
                Some(window) => rt.block_on(screen::run_window(window)),
                None => rt.block_on(inside::run_inside()),
            });
        match ran {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("mecha-site: {e:#}");
                std::process::exit(2);
            }
        }
    }
    let unpacking = match std::env::args().nth(1).as_deref() {
        Some("unpack") => std::env::args().nth(2),
        _ => None,
    };
    let done = match unpacking {
        Some(bytes) => unpack(&bytes),
        None => first(),
    };
    if let Err(e) = done {
        eprintln!("mecha-site: {e:#}");
    }
    power_off();
}

/// What a session and an unpacking both start with.
fn system_mounts() -> Result<()> {
    let s = libc::MS_NOSUID | libc::MS_NODEV;
    mount("proc", "/proc", "proc", s | libc::MS_NOEXEC, "")?;
    mount("sys", "/sys", "sysfs", s | libc::MS_NOEXEC | libc::MS_RDONLY, "")?;
    // The kernel may have mounted it already.
    let _ = mount("dev", "/dev", "devtmpfs", libc::MS_NOSUID, "");
    for dir in ["/dev/shm", "/dev/pts"] {
        std::fs::create_dir_all(dir).with_context(|| format!("making {dir}"))?;
    }
    mount("shm", "/dev/shm", "tmpfs", s | libc::MS_NOEXEC, "mode=1777")?;
    mount("pts", "/dev/pts", "devpts", libc::MS_NOSUID | libc::MS_NOEXEC, "")?;
    mount("tmp", "/tmp", "tmpfs", s | libc::MS_NOEXEC, "size=256m,mode=1777")?;
    std::fs::create_dir(inside::PROFILE)?;
    Ok(())
}

/// The third disk, writable, at the path [`power_off`] writes out.
fn mount_kept() -> Result<()> {
    let s = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    mount("/dev/vdc", inside::PROFILE, "ext4", s, "errors=remount-ro")
}

fn unpack(bytes: &str) -> Result<()> {
    let bytes: u64 = bytes.parse().context("the zip's length")?;
    system_mounts()?;
    mount_kept().context("the empty disk")?;
    let at = std::path::Path::new(inside::PROFILE);
    let (zip, out) = (at.join("chrome.zip"), at.join("out"));
    // `unzip` seeks from a file's end, and a disk is rounded up to a
    // sector, so it is given a file of the length that was fetched.
    let copied = io::copy(
        &mut File::open("/dev/vdb")?.take(bytes),
        &mut File::create(&zip)?,
    )?;
    if copied != bytes {
        bail!("the zip is {copied} bytes and not {bytes}");
    }
    let status = Command::new("/usr/bin/unzip")
        .env_clear()
        .arg("-q")
        .arg(&zip)
        .arg("-d")
        .arg(&out)
        .stdin(Stdio::null())
        .status()
        .context("starting unzip")?;
    if !status.success() {
        bail!("unzip ended with {status}");
    }
    std::fs::remove_file(&zip)?;
    // Google's zip holds one folder, and the browser's disk is what is in it.
    // Paths and not entries: an entry holds its directory open, and the disk
    // could then not be let go.
    let mut held = std::fs::read_dir(&out)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    let (Some(folder), true) = (held.pop(), held.is_empty()) else {
        bail!("the zip does not hold one folder");
    };
    for entry in std::fs::read_dir(&folder)? {
        let entry = entry?;
        std::fs::rename(entry.path(), at.join(entry.file_name()))?;
    }
    std::fs::remove_dir(&folder)?;
    std::fs::remove_dir(&out)?;
    if !at.join("chrome").is_file() {
        bail!("the zip holds no chrome");
    }
    let held = CString::new(inside::PROFILE).expect("no NUL");
    // SAFETY: a NUL-terminated string that lives for the call.
    if unsafe { libc::umount2(held.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error()).context("writing the disk out");
    }
    // SAFETY: takes nothing.
    unsafe { libc::sync() };
    let mut console = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open("/dev/hvc1")
        .context("the console")?;
    raw(&console)?;
    console.write_all(UNPACKED)?;
    Ok(())
}

fn first() -> Result<()> {
    system_mounts()?;
    let s = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_RDONLY;
    // The one placed at install is erofs; one the vault unpacked is ext4.
    mount("/dev/vdb", BROWSER_DISK, "erofs", s, "")
        .or_else(|_| mount("/dev/vdb", BROWSER_DISK, "ext4", s, ""))
        .context("the browser's disk")?;
    // The site's profile, at the path the shared inside program knows.
    mount_kept().context("the site's disk")?;
    std::os::unix::fs::chown(inside::PROFILE, Some(NOBODY), Some(NOBODY))?;

    loopback_up().context("bringing up lo")?;

    // The second console is a terminal until it is told not to be, and
    // stays told for as long as a descriptor holds it open.
    let mut console = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open("/dev/hvc1")
        .context("the console")?;
    raw(&console)?;
    console.write_all(READY)?;
    let mut len = [0; 4];
    console.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_TOLD {
        bail!("the instructions are {len} bytes");
    }
    let mut told = vec![0; len];
    console.read_exact(&mut told)?;
    let told = String::from_utf8(told).context("the instructions")?;
    let asked: serde_json::Value = serde_json::from_str(&told).context("the instructions")?;
    if asked.get(screen::TOLD).is_some_and(|w| !w.is_null()) {
        mount(WINDOW_POLICY, POLICY, "", libc::MS_BIND, "").context("the window's policy")?;
    }

    let mut command = Command::new("/proc/self/exe");
    command
        .arg("browser")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/tmp")
        .env(inside::INSIDE_ENV, told)
        .current_dir("/tmp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    // SAFETY: only system calls between fork and exec. The bounding set
    // goes first, while the capability to drop it is held.
    unsafe {
        command.pre_exec(|| {
            for cap in 0..64 {
                libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0);
            }
            let dropped = libc::setgroups(0, std::ptr::null()) == 0
                && libc::setgid(NOBODY) == 0
                && libc::setuid(NOBODY) == 0
                && libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0;
            match dropped {
                true => Ok(()),
                false => Err(io::Error::last_os_error()),
            }
        });
    }
    let mut child = command.spawn().context("starting the browser's half")?;
    let mut to = child.stdin.take().context("no input")?;
    let mut from = child.stdout.take().context("no output")?;
    let mut ear = console.try_clone()?;
    // Ends with the VM: nothing tells a console's reader that the other end
    // has gone.
    std::thread::spawn(move || carry(&mut ear, &mut to));
    carry(&mut from, &mut console);
    // Every other orphan is the browser's, and dies with the VM.
    let status = child.wait()?;
    if !status.success() {
        eprintln!("mecha-site: the browser's half ended with {status}");
    }
    Ok(())
}

fn carry(from: &mut impl Read, to: &mut impl Write) {
    let mut chunk = vec![0; 64 * 1024];
    loop {
        match from.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                if to.write_all(&chunk[..n]).is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

fn mount(from: &str, at: &str, kind: &str, flags: libc::c_ulong, data: &str) -> Result<()> {
    let c = |s: &str| CString::new(s).expect("no NUL in a mount's words");
    let (from, to, fs, with) = (c(from), c(at), c(kind), c(data));
    // SAFETY: four NUL-terminated strings that live for the call.
    let done = unsafe {
        libc::mount(from.as_ptr(), to.as_ptr(), fs.as_ptr(), flags, with.as_ptr().cast())
    };
    if done != 0 {
        return Err(io::Error::last_os_error()).with_context(|| format!("mounting {at}"));
    }
    Ok(())
}

/// The relay listens on the VM's own loopback, which a kernel leaves down
/// until its first program says otherwise. It is the only network there is.
fn loopback_up() -> io::Result<()> {
    // SAFETY: a zeroed `ifreq` is valid; its name is a NUL-terminated `lo`;
    // the socket is owned here, and both calls read and write only `asked`.
    unsafe {
        let mut asked: libc::ifreq = std::mem::zeroed();
        asked.ifr_name[0] = b'l' as libc::c_char;
        asked.ifr_name[1] = b'o' as libc::c_char;
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let socket = <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd);
        asked.ifr_ifru.ifru_flags = libc::IFF_UP as libc::c_short;
        if libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFFLAGS as _, &asked) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn raw(console: &File) -> Result<()> {
    let fd = console.as_raw_fd();
    let mut t = std::mem::MaybeUninit::<libc::termios>::zeroed();
    // SAFETY: the descriptor is open, and `t` is filled before it is read.
    let done = unsafe {
        libc::tcgetattr(fd, t.as_mut_ptr()) == 0 && {
            let mut t = t.assume_init();
            libc::cfmakeraw(&mut t);
            libc::tcsetattr(fd, libc::TCSANOW, &t) == 0
        }
    };
    if !done {
        return Err(io::Error::last_os_error()).context("setting the console raw");
    }
    Ok(())
}

/// The profile is on the site's disk before the VM is gone.
fn power_off() -> ! {
    // SAFETY: plain system calls; the first process has nothing after them.
    unsafe {
        libc::kill(-1, libc::SIGKILL);
        while libc::waitpid(-1, std::ptr::null_mut(), 0) > 0 {}
        let at = CString::new(inside::PROFILE).expect("no NUL");
        libc::umount2(at.as_ptr(), 0);
        libc::sync();
        libc::reboot(libc::LINUX_REBOOT_CMD_POWER_OFF);
    }
    loop {
        std::thread::park();
    }
}
