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

pub struct Client {
    stream: UnixStream,
}

impl Client {
    pub fn connect(socket: &Path) -> Result<Client, Refused> {
        let stream = UnixStream::connect(socket).map_err(|e| Refused {
            kind: RefusalKind::Protocol,
            message: format!("cannot reach the vault at {}: {e}", socket.display()),
        })?;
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

    pub fn definitions(&mut self) -> Result<Definitions, Refused> {
        match self.ask(&Request::Definitions, None)? {
            Response::Definitions { definitions } => Ok(definitions),
            other => Err(unexpected(other)),
        }
    }
}
