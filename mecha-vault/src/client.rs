//! The other end of the socket, for the owner's command and, later, the
//! relay. It blocks, holds one connection and keeps nothing.

use crate::definition::{plain_segment, Definitions};
use crate::entry::{Digest, Entry, Handle, NewEntry};
use crate::fetch::{Invoice, Period, BUDGET, MAX_FILE, MAX_INVOICES};
use crate::month::{Rows, SavedFile, MAX_HANDED, MAX_NEEDED};
use crate::proto::{RefusalKind, Request, Response, MAX_ANSWER};
use crate::seal::Secret;
use crate::store::{Listed, Listing};
use std::fmt;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// A refusal from the service, or a failure to reach it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub kind: RefusalKind,
    pub message: String,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

fn transport(e: io::Error) -> Refused {
    Refused {
        kind: RefusalKind::Protocol,
        message: format!("the vault did not answer: {e}"),
    }
}

fn unexpected(response: Response) -> Refused {
    match response {
        Response::Refused { kind, message } => Refused { kind, message },
        other => Refused {
            kind: RefusalKind::Protocol,
            message: format!("the vault answered something else: {other:?}"),
        },
    }
}

/// How long any request but a fetch waits for its answer.
const WAIT: Duration = Duration::from_secs(30);
/// The longest one step of a sign-in takes.
pub(crate) const SIGNING: Duration = Duration::from_secs(120);

pub struct Client {
    stream: UnixStream,
}

/// The vault's own account on a Mac, as `scripts/vault/install-macos.sh`
/// makes it.
#[cfg(target_os = "macos")]
pub const MAC_VAULT_USER: &str = "_mechavault";

/// On a Mac the socket is flat in `/var/run`, a directory another system
/// account can write (`VAULT-DESIGN.md` §12.2), so a listener could stand at
/// the vault's name and be handed what `add` sends. At the vault's own path
/// nothing is sent until the other end is shown to be the vault's user; a
/// path a caller named (a test's) is the caller's to vouch for. Linux's
/// socket sits in a directory only root can write, so the name is proof.
/// Whether `socket` names the vault's own socket, by where it is and not
/// how it is spelled: on a Mac `/var` is a link to `/private/var`, and the
/// other spelling must not skip the check. The directory is resolved, not
/// the socket, which need not exist yet; one that does not resolve is
/// compared as written. The service asks the same of the path it is
/// started at, so the two ends agree on which path is the vault's.
#[cfg(target_os = "macos")]
pub fn is_the_vaults_path(socket: &Path) -> bool {
    let resolved = |path: &Path| -> std::path::PathBuf {
        match (path.parent(), path.file_name()) {
            (Some(dir), Some(name)) => std::fs::canonicalize(dir)
                .map(|dir| dir.join(name))
                .unwrap_or_else(|_| path.to_path_buf()),
            _ => path.to_path_buf(),
        }
    };
    resolved(socket) == resolved(Path::new(crate::relay::SOCKET))
}

#[cfg(target_os = "macos")]
fn peer_is_the_vault(socket: &Path, stream: &UnixStream) -> Result<(), Refused> {
    if !is_the_vaults_path(socket) {
        return Ok(());
    }
    let refused = |message: String| Refused {
        kind: RefusalKind::Protocol,
        message,
    };
    let want = crate::accounts::uid_of(MAC_VAULT_USER).ok_or_else(|| {
        refused(format!(
            "there is no `{MAC_VAULT_USER}` account, so whatever answers at {} \
             cannot be shown to be the vault; nothing was sent",
            socket.display()
        ))
    })?;
    answered_by(socket, stream, want, MAC_VAULT_USER)
}

/// Whether the other end of `stream` is root or uid `want`, the uid of the
/// account `name` and of no other, refused by name if not.
#[cfg(target_os = "macos")]
fn answered_by(
    socket: &Path,
    stream: &UnixStream,
    want: libc::uid_t,
    name: &str,
) -> Result<(), Refused> {
    use std::os::fd::AsRawFd;
    let refused = |message: String| Refused {
        kind: RefusalKind::Protocol,
        message,
    };
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: writes two ids for a socket we hold.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(refused(format!(
            "who answers at {} cannot be read: {}; nothing was sent",
            socket.display(),
            io::Error::last_os_error()
        )));
    }
    // launchd calls `listen` on the socket it makes, and a unix socket's
    // peer credentials are the listener's, so the vault started by launchd
    // reads as root; only root could stand there that way. The vault's own
    // uid is the other honest answer (a vault that bound its own socket),
    // taken only while no other account holds it: an account sharing the
    // uid is the same principal to the kernel (§12.2's uid row).
    if uid == 0 {
        return Ok(());
    }
    if uid != want {
        return Err(refused(format!(
            "what answers at {} is uid {uid}, not root's or the vault's \
             (`{name}`, uid {want}); nothing was sent",
            socket.display()
        )));
    }
    crate::accounts::uid_is_only(uid, name).map_err(|why| {
        refused(format!(
            "what answers at {} is uid {uid}, and {why}; nothing was sent",
            socket.display()
        ))
    })
}

#[cfg(all(test, target_os = "macos"))]
mod peer_tests {
    use super::*;

    /// The vault's path under its other spelling is still the vault's, so
    /// the peer check is not skipped by naming `/private/var`; a path
    /// elsewhere is the caller's.
    #[test]
    fn the_vaults_path_is_known_by_either_spelling() {
        let written = Path::new(crate::relay::SOCKET);
        assert!(is_the_vaults_path(written));
        let other = Path::new("/private").join(written.strip_prefix("/").unwrap());
        assert!(is_the_vaults_path(&other), "{other:?}");
        assert!(!is_the_vaults_path(Path::new("/tmp/mecha-vault.sock")));
    }

    /// A listener of the expected uid passes; one of any other is refused
    /// before a byte is written, and says so.
    #[test]
    fn only_the_expected_uid_is_spoken_to() {
        // SAFETY: getuid cannot fail.
        if unsafe { libc::getuid() } == 0 {
            // Root at the other end is always spoken to, so nothing here
            // could be refused.
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let stream = UnixStream::connect(&path).unwrap();
        let (_accepted, _) = listener.accept().unwrap();
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        let my_name = crate::accounts::accounts_with_uid(me).unwrap().remove(0);
        // This user is one account's, so as the expected uid and name it
        // passes; under another name the same uid is refused.
        assert_eq!(answered_by(&path, &stream, me, &my_name), Ok(()));
        let why = answered_by(&path, &stream, me, MAC_VAULT_USER).unwrap_err();
        assert!(why.message.contains("nothing was sent"), "{why}");
        let why = answered_by(&path, &stream, me + 1, &my_name).unwrap_err();
        assert!(why.message.contains("nothing was sent"), "{why}");
        assert!(why.message.contains(&format!("uid {me}")), "{why}");
        // Any path but the vault's own is the caller's to vouch for.
        assert_eq!(peer_is_the_vault(&path, &stream), Ok(()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

impl Client {
    pub fn connect(socket: &Path) -> Result<Client, Refused> {
        let stream = UnixStream::connect(socket).map_err(|e| Refused {
            kind: RefusalKind::Protocol,
            message: format!("cannot reach the vault at {}: {e}", socket.display()),
        })?;
        #[cfg(target_os = "macos")]
        peer_is_the_vault(socket, &stream)?;
        stream.set_read_timeout(Some(WAIT)).map_err(transport)?;
        stream.set_write_timeout(Some(WAIT)).map_err(transport)?;
        Ok(Client { stream })
    }

    fn ask(&mut self, request: &Request, value: Option<&Secret>) -> Result<Response, Refused> {
        let text = serde_json::to_vec(request).map_err(|e| transport(io::Error::other(e)))?;
        self.stream
            .write_all(&(text.len() as u32).to_be_bytes())
            .and_then(|()| self.stream.write_all(&text))
            .and_then(|()| match value {
                Some(secret) => self.stream.write_all(secret.expose()),
                None => Ok(()),
            })
            .and_then(|()| self.stream.flush())
            .map_err(transport)?;

        let mut len = [0u8; 4];
        self.stream.read_exact(&mut len).map_err(transport)?;
        let len = u32::from_be_bytes(len) as usize;
        if len > MAX_ANSWER {
            return Err(transport(io::Error::other(
                "the answer is larger than any answer",
            )));
        }
        let mut frame = vec![0u8; len];
        self.stream.read_exact(&mut frame).map_err(transport)?;
        serde_json::from_slice(&frame).map_err(|e| transport(io::Error::other(e)))
    }

    /// Hands a value to the vault. This is the last place it is held
    /// outside it.
    pub fn add(&mut self, entry: &NewEntry, secret: &Secret) -> Result<Entry, Refused> {
        let request = Request::Add {
            entry: entry.clone(),
            secret_len: secret.expose().len(),
        };
        match self.ask(&request, Some(secret))? {
            Response::Added { entry } => Ok(entry),
            other => Err(unexpected(other)),
        }
    }

    /// Approves the entry that was shown, for the definition that was
    /// shown with it, if its vendor has one.
    pub fn approve(
        &mut self,
        handle: &Handle,
        shown: &Digest,
        definition: Option<&Digest>,
    ) -> Result<Entry, Refused> {
        let request = Request::Approve {
            handle: handle.clone(),
            shown: *shown,
            definition: definition.copied(),
        };
        match self.ask(&request, None)? {
            Response::Approved { entry } => Ok(entry),
            other => Err(unexpected(other)),
        }
    }

    pub fn remove(&mut self, handle: &Handle) -> Result<(), Refused> {
        let request = Request::Remove {
            handle: handle.clone(),
        };
        match self.ask(&request, None)? {
            Response::Removed => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    pub fn list(&mut self) -> Result<Listing, Refused> {
        match self.ask(&Request::List, None)? {
            Response::Listing { listing } => Ok(listing),
            other => Err(unexpected(other)),
        }
    }

    /// One entry, as a listing would show it.
    pub fn get(&mut self, handle: &Handle) -> Result<Listed, Refused> {
        let request = Request::Get {
            handle: handle.clone(),
        };
        match self.ask(&request, None)? {
            Response::Entry { listed } => Ok(listed),
            other => Err(unexpected(other)),
        }
    }

    pub fn check(&mut self, handle: &Handle) -> Result<(), Refused> {
        let request = Request::Check {
            handle: handle.clone(),
        };
        match self.ask(&request, None)? {
            Response::Opens => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// A vendor's invoices for one month. The service bounds the whole
    /// fetch, and this waits that long and a little more.
    pub fn fetch(&mut self, vendor: &str, period: Period) -> Result<Vec<Invoice>, Refused> {
        self.with_files(BUDGET, |client| client.fetch_files(vendor, period))
    }

    /// One of the reads a vendor's definition lists as a lookup: the
    /// status it was answered with, and the body.
    pub fn lookup(&mut self, vendor: &str, target: &str) -> Result<(u16, Vec<u8>), Refused> {
        let request = Request::Lookup {
            vendor: vendor.to_string(),
            target: target.to_string(),
        };
        self.with_files(crate::lookup::BUDGET, |client| {
            match client.ask(&request, None)? {
                Response::Looked { status, len } if len <= crate::lookup::MAX_BODY => {
                    let mut body = vec![0u8; len];
                    client.stream.read_exact(&mut body).map_err(transport)?;
                    Ok((status, body))
                }
                Response::Looked { .. } => Err(transport(io::Error::other(
                    "the answer is larger than any answer",
                ))),
                other => Err(unexpected(other)),
            }
        })
    }

    /// One request whose answer is a frame and then files, waited for
    /// `wait` and a little more.
    fn with_files<T>(
        &mut self,
        wait: Duration,
        ask: impl FnOnce(&mut Client) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        self.stream
            .set_read_timeout(Some(wait + Duration::from_secs(30)))
            .map_err(transport)?;
        let answered = ask(self);
        // The wait is this request's and no later one's.
        let restored = self.stream.set_read_timeout(Some(WAIT));
        if answered
            .as_ref()
            .is_err_and(|refused| refused.kind == RefusalKind::Protocol)
            || restored.is_err()
        {
            // The files follow the frame whether or not this end took
            // them. A connection left part way through them would read
            // a file's bytes as the next frame's length, so it is
            // closed, and a later request on it fails as what it is.
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
        answered
    }

    /// Sets the vendors a month needs. The answer is the list as it was
    /// stored.
    pub fn need(&mut self, period: Period, vendors: &[String]) -> Result<Vec<String>, Refused> {
        let request = Request::Need {
            period,
            vendors: vendors.to_vec(),
        };
        match self.ask(&request, None)? {
            Response::Needed { vendors } => Ok(vendors),
            other => Err(unexpected(other)),
        }
    }

    /// A month's rows, each with its files. The service waits for its
    /// fetches up to its own limit, and this waits that and a little
    /// more.
    pub fn month(&mut self, period: Period) -> Result<Rows, Refused> {
        self.with_files(crate::month::WAIT, |client| client.month_files(period))
    }

    fn month_files(&mut self, period: Period) -> Result<Rows, Refused> {
        let rows = match self.ask(&Request::Month { period }, None)? {
            Response::Month { vendors } => vendors,
            other => return Err(unexpected(other)),
        };
        // What is set aside is bounded before a byte is read.
        let within = rows.len() <= MAX_NEEDED
            && rows.iter().all(|row| {
                row.files.len() <= MAX_INVOICES && row.files.iter().all(|f| f.len <= MAX_FILE)
            })
            && rows
                .iter()
                .flat_map(|row| &row.files)
                .map(|file| file.len)
                .sum::<usize>()
                <= MAX_HANDED;
        if !within {
            return Err(transport(io::Error::other(
                "the answer names more than a month hands over",
            )));
        }
        if !rows
            .iter()
            .flat_map(|row| &row.files)
            .all(|file| plain_segment(&file.id))
        {
            return Err(transport(io::Error::other(
                "the answer names an invoice by an id that is not a plain name",
            )));
        }
        let mut month = Vec::with_capacity(rows.len());
        for row in rows {
            let mut files = Vec::with_capacity(row.files.len());
            for named in &row.files {
                let mut file = vec![0u8; named.len];
                self.stream.read_exact(&mut file).map_err(transport)?;
                files.push(file);
            }
            month.push((row, files));
        }
        Ok(month)
    }

    /// Says which of a month's files were written, so they are not
    /// handed over again.
    pub fn saved(&mut self, period: Period, files: &[SavedFile]) -> Result<(), Refused> {
        let request = Request::Saved {
            period,
            files: files.to_vec(),
        };
        match self.ask(&request, None)? {
            Response::Noted => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    fn fetch_files(&mut self, vendor: &str, period: Period) -> Result<Vec<Invoice>, Refused> {
        let request = Request::Fetch {
            vendor: vendor.to_string(),
            period,
        };
        let rows = match self.ask(&request, None)? {
            Response::Fetched { invoices } => invoices,
            other => return Err(unexpected(other)),
        };
        // What is set aside is bounded before a byte is read.
        if rows.len() > MAX_INVOICES || rows.iter().any(|row| row.len > MAX_FILE) {
            return Err(transport(io::Error::other(
                "the answer names more than a fetch hands over",
            )));
        }
        // An invoice's id is a plain segment wherever one is held, and
        // the service's word for it is not taken either.
        if !rows.iter().all(|row| plain_segment(&row.id)) {
            return Err(transport(io::Error::other(
                "the answer names an invoice by an id that is not a plain name",
            )));
        }
        let mut invoices = Vec::with_capacity(rows.len());
        for row in rows {
            let mut file = vec![0u8; row.len];
            self.stream.read_exact(&mut file).map_err(transport)?;
            invoices.push(Invoice {
                id: row.id,
                period: row.period,
                amount_cents: row.amount_cents,
                file,
            });
        }
        Ok(invoices)
    }

    /// How long the next request would wait for its answer.
    #[cfg(test)]
    pub(crate) fn waits(&self) -> Option<Duration> {
        self.stream.read_timeout().ok().flatten()
    }

    /// A code to enrol a passkey with, and the page to take it to.
    pub fn invite(&mut self) -> Result<(String, String), Refused> {
        match self.ask(&Request::Invite, None)? {
            Response::Invited { code, page } => Ok((code, page)),
            other => Err(unexpected(other)),
        }
    }

    pub fn passkeys(&mut self) -> Result<Vec<crate::store::Enrolled>, Refused> {
        match self.ask(&Request::Passkeys, None)? {
            Response::Passkeys { keys } => Ok(keys),
            other => Err(unexpected(other)),
        }
    }

    pub fn forget_passkey(&mut self, id: &str) -> Result<(), Refused> {
        match self.ask(&Request::ForgetPasskey { id: id.into() }, None)? {
            Response::Forgotten => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// Where the vault's own page can be opened, and whether it is meant to
    /// have one at all.
    pub fn page(&mut self) -> Result<(Option<String>, bool), Refused> {
        match self.ask(&Request::Page, None)? {
            Response::Page {
                address,
                configured,
            } => Ok((address, configured)),
            other => Err(unexpected(other)),
        }
    }

    pub fn sign_in(&mut self, site: &str) -> Result<crate::signing::Step, Refused> {
        self.step(&Request::SignIn { site: site.into() }, None)
    }

    pub fn sign_in_with(
        &mut self,
        turn: &str,
        form: crate::site::signin::Form,
    ) -> Result<crate::signing::Step, Refused> {
        let turn = turn.into();
        self.step(&Request::SignInWith { turn, form }, None)
    }

    pub fn emailed(&mut self, turn: &str, value: &Secret) -> Result<crate::signing::Step, Refused> {
        self.step(
            &Request::SignInEmailed {
                turn: turn.into(),
                secret_len: value.expose().len(),
            },
            Some(value),
        )
    }

    /// The names of the sites that are set up.
    pub fn sites(&mut self) -> Result<Vec<String>, Refused> {
        match self.ask(&Request::Sites, None)? {
            Response::Sites { names } => Ok(names),
            other => Err(unexpected(other)),
        }
    }

    pub(crate) fn held(&mut self, request: &Request) -> Result<serde_json::Value, Refused> {
        match self.ask(request, None)? {
            Response::Held { card } => Ok(card),
            other => Err(unexpected(other)),
        }
    }

    pub fn read_site(&mut self, site: &str) -> Result<crate::reading::Read, Refused> {
        self.read(&Request::ReadSite { site: site.into() })
    }

    pub fn read_step(
        &mut self,
        turn: &str,
        step: crate::site::Step,
    ) -> Result<crate::reading::Read, Refused> {
        let turn = turn.into();
        self.read(&Request::ReadStep { turn, step })
    }

    pub fn read_end(&mut self, turn: &str) -> Result<crate::reading::Read, Refused> {
        self.read(&Request::ReadEnd { turn: turn.into() })
    }

    fn read(&mut self, request: &Request) -> Result<crate::reading::Read, Refused> {
        self.with_files(SIGNING, |client| match client.ask(request, None)? {
            Response::Read { read } => Ok(read),
            other => Err(unexpected(other)),
        })
    }

    fn step(
        &mut self,
        request: &Request,
        value: Option<&Secret>,
    ) -> Result<crate::signing::Step, Refused> {
        // A site opens, answers and closes in this one request.
        self.with_files(SIGNING, |client| match client.ask(request, value)? {
            Response::SignIn { step } => Ok(step),
            other => Err(unexpected(other)),
        })
    }

    pub fn browser(&mut self) -> Result<Option<crate::proto::BrowserStatus>, Refused> {
        match self.ask(&Request::Browser, None)? {
            Response::Browser { browser } => Ok(browser),
            other => Err(unexpected(other)),
        }
    }

    pub fn definitions(&mut self) -> Result<Definitions, Refused> {
        match self.ask(&Request::Definitions, None)? {
            Response::Definitions { definitions } => Ok(definitions),
            other => Err(unexpected(other)),
        }
    }
}
