//! The owner at a terminal: a value typed with echo off, and a yes.
//!
//! Both read `/dev/tty` and not stdin. A value piped in would have been
//! written somewhere first (a script, a shell's history, a transcript),
//! and a yes piped in is not the owner's. With no terminal, both refuse.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use zeroize::Zeroizing;

fn terminal() -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|e| io::Error::other(format!("this needs a terminal, and there is none: {e}")))
}

/// Puts the terminal's settings back when dropped: on an answer, an error
/// or a panic. Not on a signal, which ends the process with nothing
/// dropped; after Ctrl-C at the prompt, `stty echo` or `reset` brings the
/// echo back, as with any command that reads a password.
struct EchoOff<'a> {
    tty: &'a File,
    saved: libc::termios,
}

impl<'a> EchoOff<'a> {
    fn new(tty: &'a File) -> io::Result<EchoOff<'a>> {
        // SAFETY: `tcgetattr` fills a zeroed termios for a descriptor this
        // process holds open for the life of `tty`.
        let saved = unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(tty.as_raw_fd(), &mut t) != 0 {
                return Err(io::Error::last_os_error());
            }
            t
        };
        let mut off = saved;
        off.c_lflag &= !libc::ECHO;
        // SAFETY: the same descriptor, and settings read from it above.
        if unsafe { libc::tcsetattr(tty.as_raw_fd(), libc::TCSAFLUSH, &off) } != 0 {
            // A terminal whose echo stays on would show the value as it is
            // typed. Refused, not done quietly.
            return Err(io::Error::other(
                "cannot turn off echo on this terminal, so nothing was read",
            ));
        }
        Ok(EchoOff { tty, saved })
    }
}

impl Drop for EchoOff<'_> {
    fn drop(&mut self) {
        // SAFETY: restoring the settings `new` read from this descriptor.
        unsafe {
            libc::tcsetattr(self.tty.as_raw_fd(), libc::TCSAFLUSH, &self.saved);
        }
    }
}

/// One line from `from`, without its end, into a buffer that never
/// grows: `max + 1` bytes are set aside before the first is read, so the
/// value is in one place and that place is wiped.
fn line(from: &mut impl Read, max: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut value = Zeroizing::new(Vec::with_capacity(max + 1));
    // Each byte passes through here on its way in, so this is wiped too.
    let mut byte = Zeroizing::new([0u8; 1]);
    loop {
        if from.read(&mut *byte)? == 0 || byte[0] == b'\n' {
            break;
        }
        if value.len() == max {
            return Err(io::Error::other(format!("that is longer than {max} bytes")));
        }
        value.push(byte[0]);
    }
    if value.last() == Some(&b'\r') {
        value.pop();
    }
    Ok(value)
}

/// Reads a value typed at the terminal, with echo off.
pub fn hidden(prompt: &str, max: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut tty = terminal()?;
    tty.write_all(prompt.as_bytes())?;
    tty.flush()?;
    let read = {
        let _quiet = EchoOff::new(&tty)?;
        line(&mut &tty, max)
    };
    // The newline the owner typed was not echoed.
    tty.write_all(b"\n")?;
    read
}

/// True only when the owner types `yes`.
pub fn yes(prompt: &str) -> io::Result<bool> {
    let mut tty = terminal()?;
    tty.write_all(prompt.as_bytes())?;
    tty.flush()?;
    Ok(line(&mut &tty, 16).is_ok_and(|typed| typed.as_slice() == b"yes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_read_without_its_end_and_never_past_its_limit() {
        assert_eq!(
            line(&mut &b"token-abc\n"[..], 32).unwrap().as_slice(),
            b"token-abc"
        );
        assert_eq!(
            line(&mut &b"token-abc\r\n"[..], 32).unwrap().as_slice(),
            b"token-abc"
        );
        assert_eq!(
            line(&mut &b"token-abc"[..], 32).unwrap().as_slice(),
            b"token-abc"
        );
        assert_eq!(line(&mut &b"\n"[..], 32).unwrap().as_slice(), b"");
        // Only the first line is taken.
        assert_eq!(
            line(&mut &b"one\ntwo\n"[..], 32).unwrap().as_slice(),
            b"one"
        );
        assert_eq!(line(&mut &b"12345678\n"[..], 8).unwrap().len(), 8);
        let err = line(&mut &b"123456789\n"[..], 8).unwrap_err().to_string();
        assert!(err.contains("longer") && !err.contains("1234"), "{err}");
    }
}
