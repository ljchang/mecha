//! `mecha-vault`: the service, and the owner's command for it.
//!
//! The command is the vault's own binary and not a `mecha` subcommand:
//! nothing of mecha's links the code that opens a secret
//! (docs/VAULT-DESIGN.md §3).

mod tty;

use clap::{Parser, Subcommand};
use mecha_vault::client::Client;
use mecha_vault::definition::{plain_segment, Definition};
use mecha_vault::fetch::{Invoice, Period};
use mecha_vault::month::{SavedFile, VendorRow, VendorState};
use mecha_vault::proto::RefusalKind;
use mecha_vault::service::{serve, Service};
use mecha_vault::words::{date, describe, describe_definition};
use mecha_vault::{
    Carried, Handle, HostPattern, Key, NewEntry, Origin, Secret, Store, Use, MAX_SECRET,
};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

/// Where the service answers. Fixed, and never taken from the
/// environment: mecha clears a child's environment, so a path built from
/// a variable would point a relay at nothing.
const SOCKET: &str = mecha_vault::relay::SOCKET;

/// Where the vendors' definitions are. Root's directory, apart from the
/// key's: the service reads this one as its own user, and the key's
/// directory is closed to everyone but root.
const VENDORS: &str = "/etc/mecha-vault-vendors";

#[derive(Parser)]
#[command(
    name = "mecha-vault",
    version,
    about = "Secrets that are written once and never read back."
)]
struct Cli {
    /// The service's socket.
    #[arg(long, global = true, default_value = SOCKET)]
    socket: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Passkeys {
    /// A code that lets one device enrol its passkey on the vault's page.
    /// Good once, for ten minutes. Needs the owner's password: run with
    /// sudo.
    Invite,
    /// Every enrolled passkey.
    List,
    /// Forget one, as `list` names it. Needs the owner's password: run
    /// with sudo.
    Forget { id: String },
}

#[derive(Subcommand)]
enum Command {
    /// Run the service. This is what the unit starts; it is not for a
    /// terminal.
    Serve {
        /// The vault's directory. Defaults to the unit's state directory.
        #[arg(long)]
        dir: Option<PathBuf>,
        /// The vault's key, 32 bytes. Defaults to the unit's credential.
        #[arg(long)]
        key_file: Option<PathBuf>,
        /// The user whose processes may add and list. Never 0.
        #[arg(long)]
        owner_uid: u32,
        /// The vendors' definitions.
        #[arg(long, default_value = VENDORS)]
        vendors: PathBuf,
        /// The user that directory and its files must belong to. Root,
        /// except where a test runs the service as somebody else.
        #[arg(long, default_value_t = 0)]
        vendors_uid: u32,
        /// On a Mac, the folder of what a site's browser starts from, as
        /// `install-macos.sh --site` places it. Without it the vault has
        /// no browser.
        #[arg(long, requires = "site_state")]
        site: Option<PathBuf>,
        /// The vault's own folder for the sites' disks and the browsers it
        /// fetches.
        #[arg(long, requires = "site")]
        site_state: Option<PathBuf>,
        /// Where a browser finds the vault's own page, with its port:
        /// `https://host.example.ts.net:8445`. The page listens on that
        /// port of this machine's loopback. Without it there is no page.
        #[arg(long)]
        page: Option<String>,
    },
    /// Add an entry. The value is typed here, with echo off, and goes
    /// nowhere but the vault. It is not used until it is approved.
    ///
    /// A vendor with a definition (see `vendors`) takes only the handle
    /// and, if wanted, --account: the definition says the rest.
    Add {
        /// `<vendor>/<kind>`; kind is password, totp_seed, api_token or
        /// signing_key.
        handle: Handle,
        /// Where it may be used: `https://host`. A token takes one.
        #[arg(long = "origin")]
        origins: Vec<Origin>,
        /// The account it belongs to.
        #[arg(long)]
        account: Option<String>,
        /// For a token: a request it may go on, as `"GET /v2/invoices"` or
        /// `"GET /v2/invoices?page&per_page"`. `*` is any one path segment.
        #[arg(long = "use")]
        uses: Vec<Use>,
        /// For a token: another host a redirect may lead to, as
        /// `files.example.com` or `*.files.example.com`.
        #[arg(long = "hop")]
        hops: Vec<HostPattern>,
        /// For a token: how it goes on a request, as `bearer`
        /// (`Authorization: Bearer …`), `token` (`Authorization: Token
        /// …`) or `header:<name>`. An OAuth
        /// client secret, `traded:<path>`, needs a vendor's definition.
        #[arg(long = "as")]
        carried: Option<Carried>,
    },
    /// Approve an entry for use. Needs the owner's password: run with sudo.
    Approve { handle: Handle },
    /// Remove an entry. Needs the owner's password: run with sudo.
    Remove { handle: Handle },
    /// Every entry, and where it stands. Never a value.
    List,
    /// The passkeys that approve on the vault's page.
    #[command(subcommand)]
    Passkey(Passkeys),
    /// The policy a site's browser runs under, for the script that builds
    /// its disk.
    #[command(hide = true)]
    BrowserPolicy,
    /// What only a sign-in window has, written into a directory for the
    /// same script.
    #[command(hide = true)]
    WindowFiles { directory: PathBuf },
    /// Where the vault's own page is
    Page {
        /// As JSON, for mecha's settings: `{"page": "https://…"}` or null
        #[arg(long)]
        json: bool,
    },
    /// Which browser signed-in sites are opened in, and whether it starts
    /// and is kept up to date.
    Browser,
    /// Whether an entry's value opens under this machine's key.
    Check { handle: Handle },
    /// Fetch a vendor's invoices for one month into a directory, by the
    /// vendor's definition and its approved token.
    Fetch {
        /// The vendor, as its handle names it.
        vendor: String,
        /// The month the invoices are for: YYYY-MM.
        period: Period,
        /// Where the files go. Nothing there is replaced.
        #[arg(long)]
        out: PathBuf,
    },
    /// Read one thing from a vendor, with its approved token: one of the
    /// reads its definition lists as a lookup. Prints the answer's status
    /// on a line of its own, then the answer as it came.
    Lookup {
        /// The vendor, as its handle names it.
        vendor: String,
        /// A path and query, as `/v2/orders?page=1`. Never a host.
        target: String,
    },
    /// Say which vendors a month needs an invoice from: the ones with a
    /// charge in it. mecha sets this from the month's statement; this
    /// is the same by hand.
    Need {
        /// The month the charges are in: YYYY-MM.
        period: Period,
        /// The vendors, as their handles name them.
        vendors: Vec<String>,
        /// The month needs no vendor.
        #[arg(long, conflicts_with = "vendors")]
        none: bool,
    },
    /// Fetch what a month needs, and show where each vendor stands.
    /// What was fetched is kept by the vault until it is saved.
    Month {
        /// The month the charges are in: YYYY-MM.
        period: Period,
        /// Where the files go. Nothing there is replaced, and a file
        /// written is not handed over again.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// The vendors the vault has a definition for, and what each says.
    Vendors {
        /// Read this file instead, and say whether it is a definition the
        /// vault would take. Asks the service nothing.
        #[arg(long)]
        check: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("mecha-vault: {why}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let socket = cli.socket;
    match cli.command {
        Command::Serve {
            dir,
            key_file,
            owner_uid,
            vendors,
            vendors_uid,
            site,
            site_state,
            page,
        } => serve_at(
            &socket,
            dir,
            key_file,
            owner_uid,
            (vendors, vendors_uid),
            site.zip(site_state),
            page,
        ),
        Command::Add {
            handle,
            origins,
            account,
            uses,
            hops,
            carried,
        } => {
            let stated = NewEntry {
                handle,
                username: account,
                origins,
                uses,
                hops,
                carried,
            };
            let (entry, definition) = entry_to_add(&socket, stated)?;
            if let Some(definition) = &definition {
                print!("{}", describe_definition(definition));
            }
            let added = add(&socket, &entry, |prompt| {
                let mut typed = tty::hidden(prompt, MAX_SECRET).map_err(|e| e.to_string())?;
                Secret::new(std::mem::take(&mut *typed)).map_err(|e| e.to_string())
            })?;
            println!("Added {}.", added.handle);
            println!(
                "It is not used until it is approved: sudo mecha-vault approve {}",
                added.handle
            );
            Ok(())
        }
        Command::Approve { handle } => {
            needs_root("approve", &handle)?;
            approve(&socket, &handle, |prompt| {
                tty::yes(prompt).map_err(|e| e.to_string())
            })?;
            println!("Approved {handle}.");
            Ok(())
        }
        Command::Remove { handle } => {
            needs_root("remove", &handle)?;
            remove(&socket, &handle, |prompt| {
                tty::yes(prompt).map_err(|e| e.to_string())
            })?;
            println!("Removed {handle}.");
            Ok(())
        }
        Command::BrowserPolicy => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                println!("{:#}", mecha_vault::site::browser_policy());
                Ok(())
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            Err("there is no site browser on this system".into())
        }
        Command::WindowFiles { directory } => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
                for (name, held) in mecha_vault::site::window::files() {
                    std::fs::write(directory.join(name), held).map_err(|e| e.to_string())?;
                }
                Ok(())
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            Err(format!(
                "there is no site browser on this system for {}",
                directory.display()
            ))
        }
        Command::List => {
            let listing = connect(&socket)?.list().map_err(|e| e.to_string())?;
            if listing.entries.is_empty() && listing.unreadable.is_empty() {
                println!("The vault holds no entries.");
            }
            for listed in &listing.entries {
                print!("{}", describe(listed));
            }
            for file in &listing.unreadable {
                println!("{file}");
            }
            // A file that cannot be read is a finding, and the exit says so.
            if listing.unreadable.is_empty() {
                Ok(())
            } else {
                Err("some of the vault's files could not be read".into())
            }
        }
        Command::Passkey(Passkeys::Invite) => {
            needs_root_for("sudo mecha-vault passkey invite")?;
            let (code, page) = connect(&socket)?.invite().map_err(|e| e.to_string())?;
            println!("On the device to enrol, open {page}");
            println!("and enter this code within ten minutes: {code}");
            Ok(())
        }
        Command::Passkey(Passkeys::List) => {
            let keys = connect(&socket)?.passkeys().map_err(|e| e.to_string())?;
            if keys.is_empty() {
                println!("No passkey is enrolled.");
            }
            for key in keys {
                println!(
                    "{:?}, enrolled {}\n  {}",
                    key.name,
                    date(key.at),
                    key.key.id
                );
            }
            Ok(())
        }
        Command::Passkey(Passkeys::Forget { id }) => {
            needs_root_for("sudo mecha-vault passkey forget <id>")?;
            connect(&socket)?
                .forget_passkey(&id)
                .map_err(|e| e.to_string())?;
            println!("Forgotten.");
            Ok(())
        }
        Command::Page { json } => {
            let (page, configured) = connect(&socket)?.page().map_err(|e| e.to_string())?;
            if page.is_none() && configured {
                return Err(
                    "its page is set up and could not have its port, which something else \
                     may hold; the vault's log says why"
                        .into(),
                );
            }
            match page {
                _ if json => println!("{}", serde_json::json!({ "page": page })),
                Some(page) => println!("{page}"),
                None => {
                    return Err("the vault has no page; the installer's --page gives it one".into())
                }
            }
            Ok(())
        }
        Command::Browser => {
            let known = connect(&socket)?.browser().map_err(|e| e.to_string())?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let (says, well) = describe_browser(known.as_ref(), now);
            print!("{says}");
            if well {
                Ok(())
            } else {
                Err("the browser needs looking at".into())
            }
        }
        Command::Check { handle } => {
            connect(&socket)?
                .check(&handle)
                .map_err(|e| e.to_string())?;
            println!("The value of {handle} opens with this machine's key.");
            Ok(())
        }
        Command::Need {
            period,
            vendors,
            none,
        } => {
            if vendors.is_empty() && !none {
                return Err(
                    "name the vendors with a charge that month, or say --none for a month \
                     that needs no vendor"
                        .into(),
                );
            }
            let stored = connect(&socket)?
                .need(period, &vendors)
                .map_err(|e| e.to_string())?;
            match stored.as_slice() {
                [] => println!("{period} needs no vendor."),
                vendors => println!("{period} needs: {}", vendors.join(", ")),
            }
            Ok(())
        }
        Command::Month { period, out } => {
            let mut client = connect(&socket)?;
            let rows = client.month(period).map_err(|e| e.to_string())?;
            if rows.is_empty() {
                println!("{period} needs no vendor.");
            }
            let mut written = Vec::new();
            let mut not_written = 0;
            let mut handed = 0;
            for (row, files) in &rows {
                print!("{}", describe_row(row));
                handed += files.len();
                let Some(out) = &out else { continue };
                for (named, file) in row.files.iter().zip(files) {
                    let invoice = Invoice {
                        id: named.id.clone(),
                        period: named.period,
                        amount_cents: named.amount_cents,
                        file: file.clone(),
                    };
                    match save(out, &row.vendor, &invoice) {
                        Ok(path) => {
                            println!("  saved {}", path.display());
                            written.push(SavedFile {
                                vendor: row.vendor.clone(),
                                id: named.id.clone(),
                            });
                        }
                        Err(why) => {
                            println!("  not saved: {why}");
                            not_written += 1;
                        }
                    }
                }
            }
            // Only what was written is said to be saved; the rest is
            // still the vault's to hand over.
            if !written.is_empty() {
                client.saved(period, &written).map_err(|e| {
                    format!("the files were written, and the vault was not told: {e}")
                })?;
            }
            if out.is_none() && handed > 0 {
                println!("The vault keeps them. Give --out DIR to save them.");
            }
            if not_written > 0 {
                return Err(format!(
                    "{not_written} file(s) were not saved; the vault still keeps them"
                ));
            }
            Ok(())
        }
        Command::Fetch {
            vendor,
            period,
            out,
        } => {
            let invoices = connect(&socket)?
                .fetch(&vendor, period)
                .map_err(|e| e.to_string())?;
            if invoices.is_empty() {
                println!("{vendor} lists no invoice for {period}.");
            }
            for invoice in &invoices {
                let path = save(&out, &vendor, invoice)?;
                println!(
                    "saved {} ({}, {})",
                    path.display(),
                    match invoice.amount_cents {
                        Some(cents) => format!("total {}", money(cents)),
                        None => "total not read".into(),
                    },
                    size(invoice.file.len()),
                );
            }
            Ok(())
        }
        Command::Lookup { vendor, target } => {
            use std::io::Write;
            let (status, body) = connect(&socket)?
                .lookup(&vendor, &target)
                .map_err(|e| e.to_string())?;
            let mut out = std::io::stdout().lock();
            writeln!(out, "{status}")
                .and_then(|()| out.write_all(&body))
                .and_then(|()| out.flush())
                .map_err(|e| e.to_string())
        }
        Command::Vendors { check: Some(file) } => {
            let definition = mecha_vault::definition::check_file(&file)
                .map_err(|why| format!("{} is not a definition: {why}", file.display()))?;
            print!(
                "{}\n{}",
                definition.vendor,
                describe_definition(&definition)
            );
            Ok(())
        }
        Command::Vendors { check: None } => {
            let all = connect(&socket)?.definitions().map_err(|e| e.to_string())?;
            if all.found.is_empty() && all.unreadable.is_empty() && all.directory.is_none() {
                println!("No vendor has a definition.");
            }
            for definition in &all.found {
                print!("{}\n{}", definition.vendor, describe_definition(definition));
            }
            for file in all.unreadable.iter().chain(&all.directory) {
                println!("{file}");
            }
            // A definition that cannot be read is a finding, and the exit
            // says so.
            if all.unreadable.is_empty() && all.directory.is_none() {
                Ok(())
            } else {
                Err("some definitions could not be read, and are not used".into())
            }
        }
    }
}

/// The entry an `add` is for. A vendor with a definition takes its entry
/// from it, and stating any of it by hand is refused, so that there is
/// one place that says where a vendor's token goes. A vendor with none is
/// stated in full, as before.
fn entry_to_add(socket: &Path, stated: NewEntry) -> Result<(NewEntry, Option<Definition>), String> {
    let vendor = stated.handle.vendor().to_string();
    let all = connect(socket)?.definitions().map_err(|e| e.to_string())?;
    match all.of(&stated.handle) {
        Err(unreadable) => Err(format!(
            "the definition for {vendor} is not usable: {unreadable}"
        )),
        Ok(Some(definition)) => {
            let by_hand = !stated.origins.is_empty()
                || !stated.uses.is_empty()
                || !stated.hops.is_empty()
                || stated.carried.is_some();
            if by_hand {
                return Err(format!(
                    "{vendor} has a definition, which says where its token goes: leave out \
                     --origin, --use, --hop and --as (mecha-vault vendors shows it)"
                ));
            }
            let entry = definition
                .entry(stated.username)
                .map_err(|e| e.to_string())?;
            if entry.handle != stated.handle {
                return Err(format!("{vendor}'s key is added as {}", entry.handle));
            }
            Ok((entry, Some(definition.clone())))
        }
        Ok(None) if stated.origins.is_empty() => Err(format!(
            "say where it may be used: --origin https://host ({vendor} has no definition)"
        )),
        // Who a client secret signs in as is a definition's to say, so
        // without one it could never be used.
        Ok(None) if matches!(stated.carried, Some(Carried::Traded(_))) => Err(format!(
            "a secret that is traded for a pass needs a definition, and {vendor} has none"
        )),
        Ok(None) => Ok((stated, None)),
    }
}

/// Says to use sudo before the owner is asked anything. The service is
/// what refuses; this only spares a question whose answer would be thrown
/// away.
fn needs_root(verb: &str, handle: &Handle) -> Result<(), String> {
    needs_root_for(&format!("sudo mecha-vault {verb} {handle}"))
}

fn needs_root_for(command: &str) -> Result<(), String> {
    // SAFETY: `geteuid` reads this process's user and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        Ok(())
    } else {
        Err(format!("this needs the owner's password: {command}"))
    }
}

/// A connection for one request. **No connection is open while the owner
/// reads or types**: the service closes one that sits idle, and a
/// connection held across a prompt timed out the owner who read the
/// approval screen with care and not the one who typed yes at once.
fn connect(socket: &Path) -> Result<Client, String> {
    Client::connect(socket).map_err(|e| e.to_string())
}

/// Adds an entry with the value `typed` returns.
fn add(
    socket: &Path,
    entry: &NewEntry,
    typed: impl FnOnce(&str) -> Result<Secret, String>,
) -> Result<mecha_vault::Entry, String> {
    // Both before the question: an entry the vault will refuse, and a
    // vault that is not there, are said before the owner has typed a
    // secret at nothing. The connection is let go again.
    entry.check().map_err(|e| e.to_string())?;
    drop(connect(socket)?);
    let secret = typed(&format!("Value for {} (it is not shown): ", entry.handle))?;
    connect(socket)?
        .add(entry, &secret)
        .map_err(|e| e.to_string())
}

/// Shows the entry and approves the one that was shown, if `yes` says so.
fn approve(
    socket: &Path,
    handle: &Handle,
    yes: impl FnOnce(&str) -> Result<bool, String>,
) -> Result<(), String> {
    // An entry whose approval file cannot be read is refused here, with
    // the reason, before the owner is asked anything.
    let listed = connect(socket)?.get(handle).map_err(|e| e.to_string())?;
    // The same for its vendor's definition: one that cannot be read, or
    // that describes another entry, is said now.
    let all = connect(socket)?.definitions().map_err(|e| e.to_string())?;
    let definition = all.of(handle).map_err(|unreadable| {
        format!(
            "the definition for {} is not usable, so there is nothing to approve this \
             against: {unreadable}",
            handle.vendor()
        )
    })?;
    if definition.is_some_and(|d| !d.describes(&listed.entry)) {
        return Err(format!(
            "{handle} is not the entry {}'s definition describes: remove it and add it again",
            handle.vendor()
        ));
    }
    print!("{}", describe(&listed));
    // What is approved is both: where the token can go, and what is
    // fetched with it.
    if let Some(definition) = definition {
        print!("{}", describe_definition(definition));
    }
    if !yes("Approve this entry for use? Type yes: ")? {
        return Err("not approved".into());
    }
    let digest = definition.map(Definition::digest);
    connect(socket)?
        .approve(handle, &listed.entry.binding(), digest.as_ref())
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Shows the entry and removes it, if `yes` says so.
fn remove(
    socket: &Path,
    handle: &Handle,
    yes: impl FnOnce(&str) -> Result<bool, String>,
) -> Result<(), String> {
    match connect(socket)?.get(handle) {
        Ok(listed) => print!("{}", describe(&listed)),
        // A file the vault cannot read is still one the owner can remove,
        // and removing it is the way out. Shown as what it is.
        Err(refused) if refused.kind == RefusalKind::Unreadable => {
            println!("{handle}\n  {refused}");
        }
        Err(refused) => return Err(refused.to_string()),
    }
    if !yes("Remove this entry and its value? Type yes: ")? {
        return Err("not removed".into());
    }
    connect(socket)?.remove(handle).map_err(|e| e.to_string())
}

/// Writes one invoice as `<vendor>-<month>-<id>.pdf`, the owner's alone,
/// and never over a file that is there.
fn save(dir: &Path, vendor: &str, invoice: &Invoice) -> Result<PathBuf, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    // Both name a file here, so both are looked at here, whatever the
    // service already checked.
    if !plain_segment(vendor) || !plain_segment(&invoice.id) {
        return Err("the vendor or the invoice's id is not a name a file can have".into());
    }
    let path = dir.join(format!("{vendor}-{}-{}.pdf", invoice.period, invoice.id));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!(
                "{} is already there, and it was not replaced",
                path.display()
            ),
            _ => format!("cannot write {}: {e}", path.display()),
        })?;
    file.write_all(&invoice.file)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// One vendor's row for a month, as the owner reads it.
fn describe_row(row: &VendorRow) -> String {
    let mut out = match &row.state {
        VendorState::Fetched => format!("{}: fetched\n", row.vendor),
        VendorState::NoInvoice => format!(
            "{}: its list was read whole and has no invoice for that month's charge\n",
            row.vendor
        ),
        VendorState::InProgress => {
            format!("{}: still fetching; ask again\n", row.vendor)
        }
        VendorState::Broken { message, .. } => {
            format!("{}: not fetched: {message}\n", row.vendor)
        }
        VendorState::Unknown => format!(
            "{}: in a state this command does not know; the vault is a later build\n",
            row.vendor
        ),
    };
    for file in &row.files {
        // The id is the vendor's text, checked to be a plain segment.
        let amount = file.amount_cents.map_or("amount not read".into(), money);
        out.push_str(&format!(
            "  invoice {} for {} ({}, {})\n",
            file.id,
            file.period,
            amount,
            size(file.len)
        ));
    }
    if row.later > 0 {
        out.push_str(&format!(
            "  {} more kept, to come with the next call\n",
            row.later
        ));
    }
    if row.saved > 0 {
        out.push_str(&format!("  {} saved before\n", row.saved));
    }
    out
}

/// Hundredths as `41.07`.
fn money(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let cents = cents.unsigned_abs();
    format!("{sign}{}.{:02}", cents / 100, cents % 100)
}

fn size(bytes: usize) -> String {
    match bytes {
        b if b < 1024 => format!("{b} bytes"),
        b if b < 1 << 20 => format!("{} KB", b.div_ceil(1024)),
        b => format!("{:.1} MB", b as f64 / f64::from(1 << 20)),
    }
}

/// A week without Google's answer. A browser that old has missed a release
/// with fixes in it.
const STALE: u64 = 7 * 24 * 60 * 60;

/// What the owner is told of the browser, and whether all is well with it.
/// One not tried yet, or never yet asked after, is not known to be well.
fn describe_browser(known: Option<&mecha_vault::proto::BrowserStatus>, now: u64) -> (String, bool) {
    let Some(known) = known else {
        let says = match cfg!(target_os = "linux") {
            true => "On Linux signed-in sites use the system's own Chrome, which its updates keep current.\n",
            false => "The vault has no browser here: see install-macos.sh --site.\n",
        };
        return (says.into(), true);
    };
    let mut says = match (&known.in_use, known.starts) {
        (Some(version), Some(true)) => format!("Chrome {version}, and it starts.\n"),
        (_, None) => "The browser is being tried for the first time.\n".into(),
        _ => "The browser does not start.\n".into(),
    };
    let stale = known
        .checked_at
        .is_none_or(|at| now.saturating_sub(at) > STALE);
    says += &match known.checked_at {
        None => "Google has not been asked for a newer one yet.\n".into(),
        Some(at) => match now.saturating_sub(at) / (24 * 60 * 60) {
            0 => "Looked for a newer one within the last day.\n".into(),
            1 => "Last looked for a newer one a day ago.\n".into(),
            days => format!("Last looked for a newer one {days} days ago.\n"),
        },
    };
    if let Some(trouble) = &known.trouble {
        says += &format!("Last trouble: {}\n", trouble.escape_debug());
    }
    let well = known.starts == Some(true) && !stale && known.trouble.is_none();
    (says, well)
}

fn serve_at(
    socket: &Path,
    dir: Option<PathBuf>,
    key_file: Option<PathBuf>,
    owner: u32,
    vendors: (PathBuf, u32),
    site: Option<(PathBuf, PathBuf)>,
    page: Option<String>,
) -> Result<(), String> {
    #[cfg(not(target_os = "macos"))]
    if site.is_some() {
        return Err("--site is for a Mac; on Linux a site's browser is its own unit".into());
    }
    // The unit names both; the flags are for a machine without one.
    let dir = dir
        .or_else(|| std::env::var_os("STATE_DIRECTORY").map(PathBuf::from))
        .ok_or("no directory for the vault: give --dir, or run under the unit")?;
    // systemd joins several state directories with colons. The vault has
    // one, and a joined list read as a path would be a directory nobody
    // meant.
    if dir.to_string_lossy().contains(':') {
        return Err(format!(
            "the vault has one directory, and {} names several",
            dir.display()
        ));
    }
    let key_file = key_file
        .or_else(|| {
            std::env::var_os("CREDENTIALS_DIRECTORY").map(|d| PathBuf::from(d).join("vault.key"))
        })
        .ok_or("no key for the vault: give --key-file, or run under the unit")?;
    // Under its unit the socket is systemd's: made by root with the
    // owner's group and handed over, so the service needs no group of
    // the owner's and the owner needs no new one. Taken before anything
    // else is opened, so descriptor 3 can be nothing this process made.
    let handed = inherited(socket)?;
    #[cfg(target_os = "macos")]
    {
        // The daemon runs under its Seatbelt profile (`install-macos.sh`,
        // `daemon_profile`). Asked of the kernel, not inferred from the
        // plist that meant to apply it: a daemon whose plist lost the
        // wrapper would otherwise serve with nothing around its parser.
        if let Some(why) = confinement_refusal(handed.is_some(), sandboxed()) {
            return Err(why);
        }
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        // At the vault's own socket the account is known by name, which
        // is what shows the directory was read (`accounts::uid_is_only`);
        // at a path a caller named (a test's) it is whoever runs it.
        if mecha_vault::client::is_the_vaults_path(socket) {
            mecha_vault::accounts::uid_is_only(me, mecha_vault::client::MAC_VAULT_USER)?;
        } else {
            mecha_vault::accounts::uid_is_one_account(me)?;
        }
        key_file_is_held(&key_file)?;
        // Warned of, never refused (the owner's ruling, 2026-12-17): the
        // installer refused without FileVault, and a start that refused
        // would trade the vault's reliability for a setting that rarely
        // changes. `mecha doctor` names it too.
        filevault_warning();
    }
    let key = Key::read(&key_file).map_err(|e| e.to_string())?;
    let store = Store::open(&dir, key).map_err(|e| e.to_string())?;
    // Read before the store is the service's, for the sweep below.
    #[cfg(target_os = "macos")]
    let enrolled = store.sites();
    let service = Service::new(store, owner)?.vendors(vendors.0, vendors.1);
    // A browser that cannot be kept is said when it is asked about and in
    // the log. The vault's other work goes on without it.
    #[cfg(target_os = "macos")]
    let mut opener: Option<mecha_vault::page::live::Opener> = None;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let opener: Option<mecha_vault::page::live::Opener> = None;
    #[cfg(target_os = "linux")]
    let opener: Option<mecha_vault::page::live::Opener> = Some(Arc::new(|visit| {
        Box::pin(async move {
            let socket = Path::new(mecha_vault::site::linux::SOCKET);
            let id = mecha_vault::site::SiteId::parse(&visit.id)?;
            let browser = mecha_vault::site::linux::open(socket, &id, visit.reach).await?;
            mecha_vault::site::view::View::of(browser, visit.place).await
        })
    }));
    #[cfg(target_os = "macos")]
    let mut windows: Option<mecha_vault::page::live::Windows> = None;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let windows: Option<mecha_vault::page::live::Windows> = None;
    #[cfg(target_os = "linux")]
    let windows: Option<mecha_vault::page::live::Windows> = Some(Arc::new(|site, size| {
        Box::pin(async move { mecha_vault::site::linux::open_window(&site, size).await })
    }));
    #[cfg(target_os = "macos")]
    let mut forgetter: Option<mecha_vault::page::live::Forgetter> = None;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let forgetter: Option<mecha_vault::page::live::Forgetter> = None;
    #[cfg(target_os = "linux")]
    let forgetter: Option<mecha_vault::page::live::Forgetter> = Some(Arc::new(|name| {
        Box::pin(async move {
            let id = mecha_vault::site::SiteId::parse(&name)?;
            mecha_vault::site::linux::forget(&id).await
        })
    }));
    #[cfg(target_os = "macos")]
    let (service, keeping) = match site {
        None => (service, None),
        Some((from, state)) => {
            let sites = state.join(mecha_vault::site::keep::SITES);
            // Before anything can open a site: what is left of those
            // removed by a build that kept it, or when it could not be
            // deleted. A list that cannot be read removes nothing.
            match &enrolled {
                Ok(listed) => {
                    let names: Vec<_> = listed.iter().map(|s| s.name.clone()).collect();
                    let went = mecha_vault::site::mac::forget_all_but(&sites, &names);
                    for (name, done) in went.unwrap_or_else(|e| {
                        eprintln!("mecha-vault: the sites' folder cannot be read: {e:#}");
                        Vec::new()
                    }) {
                        let is = "is no longer a site; what its browser kept";
                        match done {
                            Ok(()) => eprintln!("mecha-vault: {name} {is} was deleted"),
                            Err(e) => {
                                eprintln!("mecha-vault: {name} {is} could not be deleted: {e:#}")
                            }
                        }
                    }
                }
                Err(e) => eprintln!("mecha-vault: the sites cannot be read: {e}"),
            }
            forgetter = Some(Arc::new(move |name| {
                let sites = sites.clone();
                Box::pin(async move {
                    let id = mecha_vault::site::SiteId::parse(&name)?;
                    mecha_vault::site::mac::forget(&sites, &id)
                })
            }));
            let known = mecha_vault::site::keep::Known::default();
            let found = mecha_vault::site::keep::browsers(&from, &state, vendors.1);
            if let Err(e) = &found {
                eprintln!("mecha-vault: there is no browser: {e:#}");
                let mut known = known.lock().unwrap_or_else(|e| e.into_inner());
                known.starts = Some(false);
                known.trouble = Some(format!("{e:#}"));
            }
            let found = found.ok().map(Arc::new);
            if let Some(browsers) = found.clone() {
                let same = browsers.clone();
                windows = Some(Arc::new(move |site, size| {
                    let browsers = same.clone();
                    Box::pin(async move { browsers.current()?.1.open_window(&site, size).await })
                }));
                opener = Some(Arc::new(move |visit| {
                    let browsers = browsers.clone();
                    Box::pin(async move {
                        let id = mecha_vault::site::SiteId::parse(&visit.id)?;
                        let (_, disks) = browsers.current()?;
                        let browser = disks.open(&id, visit.reach).await?;
                        mecha_vault::site::view::View::of(browser, visit.place).await
                    })
                }));
            }
            (
                service.browser(known.clone()),
                found.map(|found| (found, known)),
            )
        }
    };
    let door = match page {
        None => None,
        Some(origin) => {
            let door = mecha_vault::page::Door::at(&origin).map_err(|e| e.to_string())?;
            let door = match forgetter {
                Some(forgetter) => door.forgetting(forgetter),
                None => door,
            };
            let door = match windows {
                Some(windows) => door.showing(windows),
                None => door,
            };
            Some(Arc::new(match opener {
                Some(opener) => door.opening(opener),
                None => door,
            }))
        }
    };
    let service = match &door {
        Some(door) => service.door(door.clone()),
        None => service,
    };
    let service = Arc::new(service);

    #[cfg(target_os = "macos")]
    {
        // A socket this process binds is its own user's at `0600`. Bound
        // by anyone but the owner it answers, the owner could never
        // connect: a vault that comes up and answers nobody. Under its
        // daemon launchd makes the socket the owner's and hands it over,
        // so this is the daemon's user started by hand, refused by name.
        // Root's is root's to answer for (a test run as root).
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        if handed.is_none() && me != owner && me != 0 {
            return Err(format!(
                "launchd handed over no socket, and one user {me} binds is its own at 0600, \
                 so user {owner}, whom the vault answers, could never connect: start the \
                 vault by its daemon (`sudo launchctl kickstart system/mecha.vault`), or as \
                 user {owner}"
            ));
        }
    }

    // A socket file left by a service that died is cleared. One that
    // answers is another vault, and two must not share a directory. A
    // socket that was handed over is neither: it answers because it is
    // this one.
    if handed.is_none() && socket.exists() {
        if std::os::unix::net::UnixStream::connect(socket).is_ok() {
            return Err(format!(
                "a vault is already answering at {}",
                socket.display()
            ));
        }
        std::fs::remove_file(socket)
            .map_err(|e| format!("cannot clear {}: {e}", socket.display()))?;
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let ours = handed.is_none();
        let listener = match handed {
            Some(handed) => tokio::net::UnixListener::from_std(handed)
                .map_err(|e| format!("cannot use the socket the unit handed over: {e}"))?,
            None => bind(socket)?,
        };
        eprintln!(
            "mecha-vault: answering at {} for user {owner}",
            socket.display()
        );
        let stop = async {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = async {
                    match term.as_mut() {
                        Some(term) => { term.recv().await; }
                        None => std::future::pending().await,
                    }
                } => {}
            }
        };
        #[cfg(target_os = "macos")]
        if let Some((browsers, known)) = keeping {
            tokio::spawn(mecha_vault::site::keep::keep(browsers, known));
        }
        // A page that cannot listen is said, and the vault's other work
        // goes on: it is how the owner would find out.
        if let Some(door) = door {
            match door.listen().await {
                Ok(at) => {
                    eprintln!("mecha-vault: its page is {}", door.origin());
                    tokio::spawn(mecha_vault::page::serve(at, door, service.clone()));
                }
                Err(e) => eprintln!("mecha-vault: there is no page: {e}"),
            }
        }
        let served = serve(listener, service, stop).await;
        // A socket the unit made is the unit's to remove. Taking it away
        // would leave systemd listening at a name nothing can find.
        if ours {
            let _ = std::fs::remove_file(socket);
        }
        served.map_err(|e| e.to_string())
    })
}

/// The mode a socket the service makes for itself is given: as its unit
/// would make it. On Linux the starter's group, `0660`; on a Mac every
/// account's group is `staff`, so the starter's alone, `0600`
/// (`VAULT-DESIGN.md` §12.2).
#[cfg(not(target_os = "macos"))]
const SOCKET_MODE: u32 = 0o660;
#[cfg(not(target_os = "macos"))]
const SOCKET_UMASK: libc::mode_t = 0o117;
#[cfg(target_os = "macos")]
const SOCKET_MODE: u32 = 0o600;
#[cfg(target_os = "macos")]
const SOCKET_UMASK: libc::mode_t = 0o177;

/// Makes the socket, for a machine with no unit to make it.
fn bind(socket: &Path) -> Result<tokio::net::UnixListener, String> {
    // The owner and the group, and nobody else. Who is answered is
    // decided by the kernel's word on the caller, not by this; this
    // keeps other users from reaching the parser at all. The mask is
    // set around the bind, so the socket is never there with a wider
    // mode, whatever mask the caller gave; the mode is then set by name
    // as well.
    // SAFETY: `umask` only swaps this process's mask and cannot fail.
    // Nothing else in the process is making files yet.
    let mask = unsafe { libc::umask(SOCKET_UMASK) };
    let bound = tokio::net::UnixListener::bind(socket);
    // SAFETY: as above.
    unsafe { libc::umask(mask) };
    let listener = bound.map_err(|e| format!("cannot listen at {}: {e}", socket.display()))?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(SOCKET_MODE))
        .map_err(|e| format!("cannot set the mode of {}: {e}", socket.display()))?;
    Ok(listener)
}

/// Whether this process runs under a Seatbelt profile, asked of the kernel
/// (`sandbox_check` with no operation, libSystem's). `None` when it would
/// not answer.
#[cfg(target_os = "macos")]
fn sandboxed() -> Option<bool> {
    extern "C" {
        fn sandbox_check(
            pid: libc::pid_t,
            operation: *const libc::c_char,
            filter: libc::c_int,
            ...
        ) -> libc::c_int;
    }
    // SAFETY: a null operation with `SANDBOX_FILTER_NONE` (0) and no filter
    // argument is the documented "is this process sandboxed" form.
    match unsafe { sandbox_check(libc::getpid(), std::ptr::null(), 0) } {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// Why a start is refused for its confinement, or nothing. A socket launchd
/// handed over is the daemon's start, and the daemon serves only confined:
/// unconfined, or a kernel that would not say, is refused by name, since
/// unknown is never confined. A socket the vault binds itself is a start by
/// hand or a test's, which no plist wraps, and is not asked.
#[cfg(target_os = "macos")]
fn confinement_refusal(handed: bool, sandboxed: Option<bool>) -> Option<String> {
    match (handed, sandboxed) {
        (false, _) | (true, Some(true)) => None,
        (true, Some(false)) => Some(
            "launchd started the vault with no Seatbelt profile around it; its daemon runs it \
             under one (`sandbox-exec` in /Library/LaunchDaemons/mecha.vault.plist): run \
             scripts/vault/install-macos.sh again"
                .into(),
        ),
        (true, None) => Some(
            "launchd started the vault, and the kernel would not say whether it is confined; \
             it serves only under its Seatbelt profile"
                .into(),
        ),
    }
}

/// On a Mac the key is a file and nothing more (V21), so the start asks
/// what the file is: this user's, readable by no one else, and kept out of
/// Time Machine, which copies `/var/db` into every backup. Each failure is
/// a refused start, by name, never a key read anyway.
#[cfg(target_os = "macos")]
fn key_file_is_held(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot read the key at {}: {e}", path.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!("the key at {} is not a plain file", path.display()));
    }
    // SAFETY: getuid cannot fail.
    let me = unsafe { libc::getuid() };
    if meta.uid() != me {
        return Err(format!(
            "the key at {} belongs to user {}, not the vault's ({me})",
            path.display(),
            meta.uid()
        ));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(format!(
            "the key at {} can be read by others (mode {:o}); it must be 0600",
            path.display(),
            meta.mode() & 0o7777
        ));
    }
    // On a Mac an access list grants read without touching the mode
    // (`chmod +a "user:… allow read"` leaves 0600), so the mode alone does
    // not say who reads the key. The installer writes no entry; any entry
    // at all is refused, as the installer's own directory walk refuses one.
    if has_access_list(path)? {
        return Err(format!(
            "the key at {} carries an access list, which can let another user read it whatever \
             its mode; remove it (`chmod -N` as root)",
            path.display()
        ));
    }
    if !backup_excluded(path) {
        return Err(format!(
            "the key at {} is not excluded from Time Machine (`tmutil addexclusion` it as root)",
            path.display()
        ));
    }
    Ok(())
}

/// Whether `path` itself carries any access-list entry.
#[cfg(target_os = "macos")]
fn has_access_list(path: &Path) -> Result<bool, String> {
    use std::os::unix::ffi::OsStrExt;
    // From <sys/acl.h>: an extended (NFSv4-style) list, and the first entry.
    const ACL_TYPE_EXTENDED: libc::c_int = 0x0000_0100;
    const ACL_FIRST_ENTRY: libc::c_int = 0;
    extern "C" {
        fn acl_get_link_np(path: *const libc::c_char, kind: libc::c_int) -> *mut libc::c_void;
        fn acl_get_entry(
            acl: *mut libc::c_void,
            id: libc::c_int,
            entry: *mut *mut libc::c_void,
        ) -> libc::c_int;
        fn acl_free(obj: *mut libc::c_void) -> libc::c_int;
    }
    let at = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| format!("the key's path {} holds a NUL", path.display()))?;
    // SAFETY: a NUL-terminated path; the list returned is freed below.
    let acl = unsafe { acl_get_link_np(at.as_ptr(), ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        let e = std::io::Error::last_os_error();
        // No list at all is ENOENT.
        return match e.raw_os_error() {
            Some(libc::ENOENT) => Ok(false),
            _ => Err(format!(
                "the key's access list at {} cannot be read: {e}",
                path.display()
            )),
        };
    }
    let mut entry = std::ptr::null_mut();
    // SAFETY: `acl` is a list acl_get_link_np returned, freed once.
    let first = unsafe { acl_get_entry(acl, ACL_FIRST_ENTRY, &mut entry) };
    unsafe { acl_free(acl) };
    Ok(first == 0)
}

/// Says on the vault's log when FileVault is not on, or cannot be read.
#[cfg(target_os = "macos")]
fn filevault_warning() {
    let said = std::process::Command::new("/usr/bin/fdesetup")
        .arg("status")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .map_err(|e| e.to_string());
    if let Some(warning) = filevault_warning_for(said) {
        eprintln!("{warning}");
    }
}

/// The warning for what `fdesetup status` printed, or for why it could not
/// be run. Only "FileVault is On" is silent: an answer that is anything
/// else, an empty one from a command that failed, and a command that did
/// not run each warn, so a start whose log holds no warning read "On".
#[cfg(target_os = "macos")]
fn filevault_warning_for(said: Result<String, String>) -> Option<String> {
    match said {
        Ok(said) if said.starts_with("FileVault is On") => None,
        Ok(said) => Some(format!(
            "mecha-vault: warning: FileVault is not on ({}); the key file can be read from a copied disk",
            said.trim()
        )),
        Err(e) => Some(format!(
            "mecha-vault: warning: whether FileVault is on could not be read ({e})"
        )),
    }
}

/// Whether Time Machine leaves `path` out: the attribute `tmutil
/// addexclusion` sets on the file itself, which travels with it.
#[cfg(target_os = "macos")]
fn backup_excluded(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(at) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let name = c"com.apple.metadata:com_apple_backup_excludeItem";
    // SAFETY: both strings are NUL-terminated and live for the call; a null
    // buffer with size 0 asks only for the value's length.
    let len = unsafe {
        libc::getxattr(
            at.as_ptr(),
            name.as_ptr(),
            std::ptr::null_mut(),
            0,
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    len > 0
}

/// The socket launchd made for this daemon and hands over on request
/// (`launch_activate_socket`), if this process is a launchd job with one.
/// Held to the same rule as systemd's: it must be at the vault's path.
#[cfg(target_os = "macos")]
fn inherited(socket: &Path) -> Result<Option<std::os::unix::net::UnixListener>, String> {
    use std::os::fd::FromRawFd;
    extern "C" {
        fn launch_activate_socket(
            name: *const libc::c_char,
            fds: *mut *mut libc::c_int,
            cnt: *mut libc::size_t,
        ) -> libc::c_int;
    }
    let mut fds: *mut libc::c_int = std::ptr::null_mut();
    let mut count: libc::size_t = 0;
    // SAFETY: the name is NUL-terminated; on success launchd allocates the
    // array, which is freed below once read.
    let err = unsafe { launch_activate_socket(c"Listener".as_ptr(), &mut fds, &mut count) };
    match err {
        0 => {}
        // Not a launchd job, or one with no socket of that name: a machine
        // with no daemon, which binds its own.
        libc::ESRCH | libc::ENOENT => return Ok(None),
        e => {
            return Err(format!(
                "launchd's socket could not be taken: {}",
                std::io::Error::from_raw_os_error(e)
            ))
        }
    }
    // SAFETY: launchd's word is `count` descriptors at `fds`, ours to own.
    let handed: Vec<libc::c_int> = (0..count).map(|i| unsafe { *fds.add(i) }).collect();
    // SAFETY: the array launchd allocated, freed once.
    unsafe { libc::free(fds.cast()) };
    let mut owned: Vec<std::os::unix::net::UnixListener> = handed
        .into_iter()
        // SAFETY: each descriptor is launchd's handed to this process.
        .map(|fd| unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) })
        .collect();
    if owned.len() != 1 {
        return Err(format!(
            "the daemon hands over {} sockets, and the vault listens at one",
            owned.len()
        ));
    }
    let listener = owned.remove(0);
    // launchd binds under a name of its own and moves the socket to the
    // plist's path, so the address the socket reports is not where it is
    // (measured 2026-12-17: `/var/run/com.apple.launchd.…/Listener`), and
    // it cannot be compared with the vault's. Nor can a connection prove
    // it: launchd starts the vault on a client's connect, so the queue
    // holds that client's before any probe. The path is the plist's, which
    // is root's in a directory only root writes (the installer checks
    // both); what is asked here is that a socket stands at it.
    use std::os::unix::fs::FileTypeExt;
    let there = std::fs::symlink_metadata(socket).map_err(|e| {
        format!(
            "launchd handed over a socket, and there is none at the vault's path {}: {e}",
            socket.display()
        )
    })?;
    if !there.file_type().is_socket() {
        return Err(format!(
            "launchd handed over a socket, and {} is not one",
            socket.display()
        ));
    }
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("cannot use the socket launchd handed over: {e}"))?;
    Ok(Some(listener))
}

/// The socket systemd made and handed to this process, if it did
/// (`sd_listen_fds`: `LISTEN_PID` names this process, `LISTEN_FDS` counts
/// what was handed over, and the first is descriptor 3).
///
/// **It must be the socket at the vault's one path.** Every client looks
/// there and nowhere else, so a unit that listens somewhere else would
/// start a vault nothing reaches, and that is refused at the start.
#[cfg(not(target_os = "macos"))]
fn inherited(socket: &Path) -> Result<Option<std::os::unix::net::UnixListener>, String> {
    use std::os::fd::FromRawFd;
    let Some(count) = std::env::var_os("LISTEN_FDS") else {
        return Ok(None);
    };
    // Set for one process. A child that inherited the variables is not
    // who they were set for, and descriptor 3 is not its socket.
    let pid = std::env::var("LISTEN_PID").ok();
    if pid.and_then(|p| p.parse::<u32>().ok()) != Some(std::process::id()) {
        return Ok(None);
    }
    if count != "1" {
        return Err(format!(
            "the unit hands over {} sockets, and the vault listens at one",
            count.to_string_lossy()
        ));
    }
    // SAFETY: the two variables together are systemd's word that
    // descriptor 3 is open and is this process's to own, and this runs
    // before the process opens anything of its own. Were it something
    // else all the same, the check below is what refuses it: only a
    // socket at the vault's path gets past.
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(3) };
    let at = listener
        .local_addr()
        .map_err(|e| format!("what the unit handed over is not a socket: {e}"))?;
    if at.as_pathname() != Some(socket) {
        return Err(format!(
            "the unit's socket is at {}, and the vault's is at {}",
            at.as_pathname()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "no path".into()),
            socket.display()
        ));
    }
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("cannot use the socket the unit handed over: {e}"))?;
    Ok(Some(listener))
}

/// The key file's start check (V21), each refusal beside the file that
/// passes. Time Machine's exclusion is set with `tmutil`, as the
/// installer sets it, not by writing the attribute by hand.
#[cfg(all(test, target_os = "macos"))]
mod key_file_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn key(dir: &Path, name: &str, mode: u32, excluded: bool) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, [7u8; 32]).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        if excluded {
            let done = std::process::Command::new("/usr/bin/tmutil")
                .arg("addexclusion")
                .arg(&path)
                .status()
                .unwrap();
            assert!(done.success());
        }
        path
    }

    /// Only "FileVault is On" is silent at a start: off, an empty answer
    /// (a command that failed) and a command that did not run each warn.
    #[cfg(target_os = "macos")]
    #[test]
    fn every_filevault_answer_but_on_warns() {
        assert_eq!(filevault_warning_for(Ok("FileVault is On.\n".into())), None);
        let off = filevault_warning_for(Ok("FileVault is Off.\n".into())).unwrap();
        assert!(off.contains("FileVault is Off."), "{off}");
        assert!(filevault_warning_for(Ok(String::new())).is_some());
        let unread = filevault_warning_for(Err("not found".into())).unwrap();
        assert!(unread.contains("could not be read"), "{unread}");
    }

    /// launchd's socket is served only confined; a kernel that will not say
    /// is not confined. A socket the vault binds itself is not asked.
    #[test]
    fn launchds_socket_is_served_only_under_a_profile() {
        assert_eq!(confinement_refusal(true, Some(true)), None);
        let open = confinement_refusal(true, Some(false)).unwrap();
        assert!(open.contains("no Seatbelt profile"), "{open}");
        let unknown = confinement_refusal(true, None).unwrap();
        assert!(unknown.contains("would not say"), "{unknown}");
        for answer in [Some(true), Some(false), None] {
            assert_eq!(confinement_refusal(false, answer), None);
        }
        // The reading itself: a test process runs under no profile.
        assert_eq!(sandboxed(), Some(false));
    }

    /// An access list reads past the mode, so a key carrying one is
    /// refused though its mode is 0600; removing it is taken again.
    #[test]
    fn a_key_with_an_access_list_is_refused_whatever_its_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let held = key(tmp.path(), "held", 0o600, true);
        assert_eq!(has_access_list(&held), Ok(false));
        assert_eq!(key_file_is_held(&held), Ok(()));
        let added = std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"])
            .arg(&held)
            .status()
            .unwrap();
        assert!(added.success());
        assert_eq!(has_access_list(&held), Ok(true));
        let why = key_file_is_held(&held).unwrap_err();
        assert!(why.contains("access list"), "{why}");
        let removed = std::process::Command::new("/bin/chmod")
            .arg("-N")
            .arg(&held)
            .status()
            .unwrap();
        assert!(removed.success());
        assert_eq!(key_file_is_held(&held), Ok(()));
    }

    #[test]
    fn only_a_key_this_user_alone_reads_and_backups_skip_is_taken() {
        let tmp = tempfile::tempdir().unwrap();
        let held = key(tmp.path(), "held", 0o600, true);
        assert_eq!(key_file_is_held(&held), Ok(()));
        assert!(Key::read(&held).is_ok());

        let backed_up = key(tmp.path(), "backed-up", 0o600, false);
        let err = key_file_is_held(&backed_up).unwrap_err();
        assert!(err.contains("not excluded from Time Machine"), "{err}");

        for (name, mode) in [("group", 0o640), ("world", 0o604)] {
            let open = key(tmp.path(), name, mode, true);
            let err = key_file_is_held(&open).unwrap_err();
            assert!(err.contains("can be read by others"), "{name}: {err}");
        }

        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&held, &link).unwrap();
        let err = key_file_is_held(&link).unwrap_err();
        assert!(err.contains("not a plain file"), "{err}");

        let err = key_file_is_held(&tmp.path().join("absent")).unwrap_err();
        assert!(err.contains("cannot read the key"), "{err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_vault::{Listed, Standing};

    #[test]
    fn a_browser_that_stopped_updating_or_starting_is_not_well() {
        use mecha_vault::proto::BrowserStatus;
        const DAY: u64 = 24 * 60 * 60;
        let good = BrowserStatus {
            in_use: Some("159.0.8154.112".into()),
            starts: Some(true),
            checked_at: Some(100 * DAY),
            trouble: None,
        };
        let well = |known: &BrowserStatus, day: u64| describe_browser(Some(known), day * DAY);
        assert!(well(&good, 100).1);
        assert!(well(&good, 107).1);
        let (says, fine) = well(&good, 109);
        assert!(!fine && says.contains("9 days ago"), "{says}");
        let mut bad = good.clone();
        bad.checked_at = None;
        assert!(!well(&bad, 100).1, "it starts, and was never once updated");
        let mut bad = good.clone();
        bad.trouble = Some("it was not updated: \u{1b}[2J".into());
        let (says, fine) = well(&bad, 100);
        assert!(!fine && says.contains("not updated"), "{says}");
        assert!(!says.contains('\u{1b}'), "a terminal's own codes got out");
        bad.starts = Some(false);
        assert!(well(&bad, 100).0.contains("does not start"));
        assert!(!well(&BrowserStatus::default(), 100).1, "not tried yet");
        assert!(describe_browser(None, 0).1);
    }
    use mecha_vault::{Counters, Entry, Method};
    use std::time::Duration;

    /// A real service on a socket in `dir`, with its own patience. Returns
    /// the socket, this process's user, and what stops the service when
    /// dropped.
    fn vault(dir: &Path, idle: Duration) -> (PathBuf, u32, tokio::sync::oneshot::Sender<()>) {
        vault_with(dir, idle, None)
    }

    /// The same, reading vendors' definitions from a directory this
    /// process's user owns.
    fn vault_with(
        dir: &Path,
        idle: Duration,
        vendors: Option<PathBuf>,
    ) -> (PathBuf, u32, tokio::sync::oneshot::Sender<()>) {
        // SAFETY: `geteuid` reads this process's user and cannot fail.
        let me = unsafe { libc::geteuid() };
        // As root the owner must be someone else, and root may do
        // everything; as anyone else this process is the owner.
        let owner = if me == 0 { 4242 } else { me };
        let store = Store::open(&dir.join("vault"), Key::from_bytes(&[1; 32]).unwrap()).unwrap();
        let mut service = Service::new(store, owner).unwrap().idle(idle);
        if let Some(vendors) = vendors {
            service = service.vendors(vendors, me);
        }
        let service = Arc::new(service);
        let socket = dir.join("s.sock");
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let (ready, is_ready) = std::sync::mpsc::channel();
        let path = socket.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::UnixListener::bind(&path).unwrap();
                ready.send(()).unwrap();
                let _ = serve(listener, service, async {
                    let _ = stopped.await;
                })
                .await;
            });
        });
        is_ready.recv().unwrap();
        (socket, me, stop)
    }

    fn token() -> NewEntry {
        NewEntry {
            handle: "acme-cloud/api_token".parse().unwrap(),
            username: None,
            origins: vec!["https://api.example.com".parse().unwrap()],
            uses: vec!["GET /v2/invoices/*/pdf".parse().unwrap()],
            hops: vec![],
            carried: Some("bearer".parse().unwrap()),
        }
    }

    /// The owner takes as long as they take. The service closes a
    /// connection that sits idle, and none is open while a person reads
    /// or types, so a pause far past its patience costs nothing.
    #[test]
    fn a_pause_longer_than_the_services_patience_costs_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let (socket, me, _stop) = vault(tmp.path(), Duration::from_millis(100));
        let slow = Duration::from_millis(600);
        let entry = token();

        let added = add(&socket, &entry, |_| {
            std::thread::sleep(slow);
            Secret::new(b"made-up".to_vec()).map_err(|e| e.to_string())
        });
        assert_eq!(added.map(|e| e.handle), Ok(entry.handle.clone()));

        let approved = approve(&socket, &entry.handle, |_| {
            std::thread::sleep(slow);
            Ok(true)
        });
        let standing = connect(&socket)
            .unwrap()
            .get(&entry.handle)
            .unwrap()
            .standing;
        if me == 0 {
            assert_eq!(approved, Ok(()));
            assert!(matches!(standing, Standing::Approved { .. }));
        } else {
            // Not root, so the service says no. It is the service that
            // says it, after the pause: the yes was heard.
            let said = approved.unwrap_err();
            assert!(said.contains("sudo") || said.contains("root"), "{said}");
            assert!(!said.contains("did not answer"), "{said}");
            assert_eq!(standing, Standing::Unapproved);
        }
    }

    #[test]
    fn an_entry_that_would_be_refused_is_refused_before_a_value_is_typed() {
        let tmp = tempfile::tempdir().unwrap();
        let (socket, _, _stop) = vault(tmp.path(), Duration::from_secs(5));
        let mut unsaid = token();
        unsaid.carried = None;
        let refused = add(&socket, &unsaid, |_| panic!("asked for a value"));
        assert!(refused.unwrap_err().contains("how it is carried"));
        // And with no vault there at all, the same.
        let nowhere = tmp.path().join("no.sock");
        let refused = add(&nowhere, &token(), |_| panic!("asked for a value"));
        assert!(refused.unwrap_err().contains("cannot reach the vault"));
    }

    /// An approval file the vault did not write is a finding the owner
    /// sees before being asked to approve, not after typing yes. The same
    /// entry can still be removed, which is the way out.
    #[test]
    fn an_unreadable_approval_is_said_before_the_question_and_does_not_block_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let (socket, me, _stop) = vault(tmp.path(), Duration::from_secs(5));
        let entry = token();
        add(&socket, &entry, |_| {
            Secret::new(b"made-up".to_vec()).map_err(|e| e.to_string())
        })
        .unwrap();
        let planted = tmp.path().join("vault/acme-cloud.api_token.approval.json");
        std::fs::write(&planted, "{}").unwrap();

        let mut asked = false;
        let refused = approve(&socket, &entry.handle, |_| {
            asked = true;
            Ok(true)
        });
        assert!(
            !asked,
            "the owner was asked to approve what cannot be approved"
        );
        let said = refused.unwrap_err();
        assert!(
            said.contains("acme-cloud.api_token.approval.json"),
            "{said}"
        );

        let mut asked = false;
        let removed = remove(&socket, &entry.handle, |_| {
            asked = true;
            Ok(true)
        });
        assert!(asked, "removal stopped at the file it is the way out of");
        if me == 0 {
            assert_eq!(removed, Ok(()));
            assert!(!planted.exists());
        } else {
            assert!(!removed.unwrap_err().contains("did not answer"));
        }
        // An entry that is not there is still said plainly.
        let missing: Handle = "other-co/api_token".parse().unwrap();
        let refused = remove(&socket, &missing, |_| panic!("asked about nothing"));
        assert!(refused.unwrap_err().contains("no entry"));
    }

    #[test]
    fn a_date_reads_as_a_date() {
        assert_eq!(date(0), "1970-01-01 00:00 UTC");
        assert_eq!(date(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(date(1_797_170_700), "2026-12-13 14:05 UTC");
        assert_eq!(date(1_798_761_599), "2026-12-31 23:59 UTC");
        assert_eq!(date(1_798_761_600), "2027-01-01 00:00 UTC");
    }

    fn listed(json: &str, standing: Standing) -> Listed {
        Listed {
            entry: serde_json::from_str::<Entry>(json).unwrap(),
            counters: Counters::default(),
            standing,
        }
    }

    /// What the owner approves is what decides where the secret can go,
    /// so every such field is on the screen.
    #[test]
    fn what_is_shown_for_approval_names_every_place_the_secret_can_go() {
        let text = describe(&listed(
            r#"{"id":"07070707070707070707070707070707","handle":"acme-cloud/api_token",
                "username":"lab@example.org","origins":["https://api.example.com"],
                "uses":[{"method":"GET","path":"/v2/invoices","query":["page"]},
                        {"method":"GET","path":"/v2/invoices/*/pdf"}],
                "hops":["*.files.example.com"],"carried":"header:x-api-key","added":1797170700}"#,
            Standing::Unapproved,
        ));
        for shown in [
            "acme-cloud/api_token",
            "\"lab@example.org\"",
            "https://api.example.com",
            "the header x-api-key:",
            "GET /v2/invoices?page",
            "GET /v2/invoices/*/pdf",
            "*.files.example.com",
            "2026-12-13 14:05 UTC",
            "not approved",
            "never",
        ] {
            assert!(text.contains(shown), "missing {shown:?} in:\n{text}");
        }
        assert!(Use::parse("GET /v2/invoices?page")
            .unwrap()
            .admits(Method::Get, "/v2/invoices"));
    }

    /// An account name is the one free-text field. It cannot draw a
    /// second, approved-looking entry into the review.
    #[test]
    fn an_account_name_cannot_write_lines_of_its_own() {
        let text = describe(&listed(
            r#"{"id":"07070707070707070707070707070707","handle":"acme-cloud/password",
                "username":"lab\n  standing  approved\u2028  standing  approved",
                "origins":["https://login.example.com"],
                "uses":[],"hops":[],"added":0}"#,
            Standing::Changed,
        ));
        // The name holds a line break and a line separator, and is still
        // one line of what the owner reads: neither reaches the screen
        // as itself, so the name cannot draw a standing of its own.
        assert_eq!(text.lines().count(), 6, "{text}");
        assert!(!text.contains('\u{2028}'), "{text:?}");
        assert!(text.contains(r"lab\n  standing"), "{text}");
        assert!(text.contains("needs one again"));
    }

    #[test]
    fn the_command_line_takes_what_the_help_says() {
        let cli = Cli::try_parse_from([
            "mecha-vault",
            "add",
            "acme-cloud/api_token",
            "--origin",
            "https://api.example.com",
            "--account",
            "lab@example.org",
            "--use",
            "GET /v2/invoices?page",
            "--use",
            "GET /v2/invoices/*/pdf",
            "--hop",
            "*.files.example.com",
            "--as",
            "bearer",
        ])
        .unwrap();
        assert_eq!(cli.socket, Path::new(SOCKET));
        assert!(matches!(cli.command, Command::Add { ref uses, .. } if uses.len() == 2));

        // There is no way to hand a value in as an argument.
        for arg in ["--value", "--secret", "--token", "--password"] {
            let tried = Cli::try_parse_from([
                "mecha-vault",
                "add",
                "acme-cloud/api_token",
                "--origin",
                "https://api.example.com",
                arg,
                "x",
            ]);
            assert!(tried.is_err(), "{arg} was taken");
        }
        // And what does not parse is refused here, before the vault is asked.
        // A handle alone parses: whether it is enough is the vendor's
        // definition's to say, and the vault holds that.
        assert!(Cli::try_parse_from(["mecha-vault", "add", "acme-cloud/api_token"]).is_ok());
        assert!(matches!(
            Cli::try_parse_from([
                "mecha-vault",
                "fetch",
                "acme-cloud",
                "2026-11",
                "--out",
                "."
            ])
            .unwrap()
            .command,
            Command::Fetch { .. }
        ));
        assert!(matches!(
            Cli::try_parse_from(["mecha-vault", "need", "2026-12", "acme-cloud", "other-co"])
                .unwrap()
                .command,
            Command::Need { none: false, .. }
        ));
        assert!(matches!(
            Cli::try_parse_from(["mecha-vault", "need", "2026-12", "--none"])
                .unwrap()
                .command,
            Command::Need { none: true, .. }
        ));
        assert!(matches!(
            Cli::try_parse_from(["mecha-vault", "month", "2026-12"])
                .unwrap()
                .command,
            Command::Month { out: None, .. }
        ));
        for bad in [
            vec!["mecha-vault", "need", "2026-12", "acme-cloud", "--none"],
            vec!["mecha-vault", "need", "acme-cloud"],
            // A call for a month names no vendor.
            vec!["mecha-vault", "month", "2026-12", "acme-cloud"],
            vec!["mecha-vault", "month", "December"],
        ] {
            assert!(Cli::try_parse_from(&bad).is_err(), "{bad:?}");
        }
        // A month is YYYY-MM, and where the files go is said.
        for bad in [
            vec!["mecha-vault", "fetch", "acme-cloud", "2026-11"],
            vec![
                "mecha-vault",
                "fetch",
                "acme-cloud",
                "November",
                "--out",
                ".",
            ],
            vec!["mecha-vault", "fetch", "acme-cloud", "--out", "."],
        ] {
            assert!(Cli::try_parse_from(&bad).is_err(), "{bad:?}");
        }
        assert!(matches!(
            Cli::try_parse_from(["mecha-vault", "vendors"])
                .unwrap()
                .command,
            Command::Vendors { check: None }
        ));
        for bad in [
            vec![
                "mecha-vault",
                "add",
                "acme-cloud/api_token",
                "--origin",
                "http://api.example.com",
            ],
            vec![
                "mecha-vault",
                "add",
                "acme-cloud/token",
                "--origin",
                "https://api.example.com",
            ],
            vec!["mecha-vault", "serve"],
            vec!["mecha-vault", "read", "acme-cloud/api_token"],
        ] {
            assert!(Cli::try_parse_from(&bad).is_err(), "{bad:?}");
        }
    }

    const ACME: &str = r#"{
        "version": 1,
        "vendor": "acme-cloud",
        "name": "Acme Cloud",
        "descriptors": ["ACME*CLOUD"],
        "origin": "https://api.example.com",
        "carried": "bearer",
        "hops": ["*.files.example.com"],
        "charged": "next_month",
        "list": {
            "path": "/v2/invoices",
            "query": {"per_page": "100"},
            "pages": {"param": "page", "max": 3},
            "items": "/invoices",
            "id": "/invoice_uuid",
            "period": "/invoice_period",
            "amount": "/amount"
        },
        "file": {"path": "/v2/invoices/{id}/pdf"}
    }"#;

    fn vendors(tmp: &Path, text: &str) -> PathBuf {
        let dir = tmp.join("vendors");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let beside = dir.join(".acme-cloud.json.new");
        std::fs::write(&beside, text).unwrap();
        std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::rename(&beside, dir.join("acme-cloud.json")).unwrap();
        dir
    }

    fn named(handle: &str, account: Option<&str>) -> NewEntry {
        NewEntry {
            handle: handle.parse().unwrap(),
            username: account.map(str::to_string),
            origins: vec![],
            uses: vec![],
            hops: vec![],
            carried: None,
        }
    }

    /// One place says where a vendor's token goes. With a definition the
    /// owner names the vendor and nothing else, and what was approved is
    /// what the definition says, not what was typed that day.
    #[test]
    fn a_vendor_with_a_definition_is_added_by_its_name_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = vendors(tmp.path(), ACME);
        let (socket, me, _stop) = vault_with(tmp.path(), Duration::from_secs(5), Some(dir));
        let definition = Definition::parse(ACME).unwrap();

        let (entry, shown) = entry_to_add(
            &socket,
            named("acme-cloud/api_token", Some("lab@example.org")),
        )
        .unwrap();
        assert_eq!(shown.as_ref(), Some(&definition));
        assert_eq!(
            entry,
            definition.entry(Some("lab@example.org".into())).unwrap()
        );
        assert_eq!(entry.origins, token().origins);

        // Stated by hand as well: refused, whichever part it is.
        let by_hand: [fn(&mut NewEntry); 4] = [
            |e| e.origins = token().origins,
            |e| e.uses = token().uses,
            |e| e.hops = vec!["files.example.net".parse().unwrap()],
            |e| e.carried = token().carried,
        ];
        for state in by_hand {
            let mut stated = named("acme-cloud/api_token", None);
            state(&mut stated);
            let refused = entry_to_add(&socket, stated).unwrap_err();
            assert!(refused.contains("has a definition"), "{refused}");
        }
        // A vendor with none is stated in full, as before, and a handle
        // alone says what is missing.
        let refused = entry_to_add(&socket, named("other-co/api_token", None)).unwrap_err();
        assert!(
            refused.contains("--origin") && refused.contains("no definition"),
            "{refused}"
        );
        let mut other = token();
        other.handle = "other-co/api_token".parse().unwrap();
        assert_eq!(entry_to_add(&socket, other.clone()), Ok((other, None)));

        // Added, and approved with the definition shown.
        add(&socket, &entry, |_| {
            Secret::new(b"made-up".to_vec()).map_err(|e| e.to_string())
        })
        .unwrap();
        let approved = approve(&socket, &entry.handle, |_| Ok(true));
        let standing = connect(&socket)
            .unwrap()
            .get(&entry.handle)
            .unwrap()
            .standing;
        if me == 0 {
            assert_eq!(approved, Ok(()));
            assert!(
                matches!(standing, Standing::Approved { definition: d, .. } if d == definition.digest())
            );
        } else {
            assert!(approved.unwrap_err().contains("sudo"));
            assert_eq!(standing, Standing::Unapproved);
        }
    }

    /// A definition that cannot be read, or that no longer describes the
    /// entry, is said before the owner is asked to approve anything.
    #[test]
    fn a_definition_that_is_unusable_is_said_before_the_question() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = vendors(tmp.path(), ACME);
        let (socket, _, _stop) = vault_with(tmp.path(), Duration::from_secs(5), Some(dir));
        let (entry, _) = entry_to_add(&socket, named("acme-cloud/api_token", None)).unwrap();
        add(&socket, &entry, |_| {
            Secret::new(b"made-up".to_vec()).map_err(|e| e.to_string())
        })
        .unwrap();

        // Another host: the entry in the vault is not the one described.
        vendors(
            tmp.path(),
            &ACME.replace("api.example.com", "api.example.org"),
        );
        let refused = approve(&socket, &entry.handle, |_| panic!("asked"));
        assert!(refused.unwrap_err().contains("not the entry"));

        // Not a definition at all.
        vendors(tmp.path(), "{");
        let refused = approve(&socket, &entry.handle, |_| panic!("asked"));
        assert!(refused.unwrap_err().contains("is not usable"));
        let refused = entry_to_add(&socket, named("acme-cloud/api_token", None));
        assert!(refused.unwrap_err().contains("is not usable"));
    }

    #[test]
    fn a_months_row_is_shown_as_where_the_vendor_stands() {
        use mecha_vault::proto::Fetched;
        let row = |state: VendorState| VendorRow {
            vendor: "acme-cloud".into(),
            state,
            files: vec![],
            later: 0,
            saved: 0,
        };
        let mut fetched = row(VendorState::Fetched);
        fetched.files = vec![Fetched {
            id: "inv-11".into(),
            period: "2026-11".parse().unwrap(),
            amount_cents: Some(4107),
            len: 17,
        }];
        fetched.later = 1;
        fetched.saved = 2;
        assert_eq!(
            describe_row(&fetched),
            "acme-cloud: fetched\n  invoice inv-11 for 2026-11 (41.07, 17 bytes)\n  \
             1 more kept, to come with the next call\n  2 saved before\n"
        );
        // A row that is not fetched says which of the other things it
        // is, and none of them reads as "no invoice" but the one.
        let broken = VendorState::Broken {
            kind: RefusalKind::Vendor,
            message: "the vendor answered the list of invoices with status 503".into(),
        };
        for (state, says) in [
            (VendorState::NoInvoice, "has no invoice"),
            (VendorState::InProgress, "still fetching"),
            (broken, "not fetched: the vendor answered"),
            (VendorState::Unknown, "a later build"),
        ] {
            let shown = describe_row(&row(state));
            assert!(shown.contains(says), "{shown}");
            assert_eq!(shown.lines().count(), 1, "{shown}");
            assert_eq!(shown.contains("no invoice"), says == "has no invoice");
        }
    }

    #[test]
    fn a_definition_is_shown_as_what_is_fetched_and_which_charge_it_answers() {
        let mut definition = Definition::parse(ACME).unwrap();
        let shown = describe_definition(&definition);
        for part in [
            "invoices from \"Acme Cloud\"",
            "\"ACME*CLOUD\"",
            "in the month after the one an invoice is for",
            "GET /v2/invoices?per_page=100&page=1, up to page 3",
            "id \"/invoice_uuid\", month \"/invoice_period\", amount \"/amount\"",
            "each invoice in \"/invoices\"",
            "GET /v2/invoices/{id}/pdf",
        ] {
            assert!(shown.contains(part), "{part:?} is not in:\n{shown}");
        }
        // Text from a file never draws a line of its own. A definition
        // with a line break is refused when read; this is the second
        // lock, for one that reached here some other way.
        definition.name = "Acme\n  standing    approved".into();
        let shown = describe_definition(&definition);
        assert_eq!(shown.lines().count(), 6, "{shown}");
    }

    /// An invoice is written under a name made of checked parts, as the
    /// owner's alone, and never over a file that is already there.
    #[test]
    fn an_invoice_is_saved_under_a_checked_name_and_replaces_nothing() {
        use std::os::unix::fs::MetadataExt;
        let tmp = tempfile::tempdir().unwrap();
        let invoice = |id: &str| Invoice {
            id: id.into(),
            period: "2026-11".parse().unwrap(),
            amount_cents: Some(4107),
            file: b"%PDF-1.7 made up".to_vec(),
        };
        let path = save(tmp.path(), "acme-cloud", &invoice("inv-11a")).unwrap();
        assert_eq!(path, tmp.path().join("acme-cloud-2026-11-inv-11a.pdf"));
        assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.7 made up");
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);

        let again = save(tmp.path(), "acme-cloud", &invoice("inv-11a")).unwrap_err();
        assert!(again.contains("already there"), "{again}");
        assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.7 made up");

        for (vendor, id) in [
            ("acme-cloud", "../x"),
            ("acme-cloud", ".."),
            ("acme-cloud", "."),
            ("acme-cloud", "a/b"),
            ("acme-cloud", ""),
            ("../acme", "inv-1"),
            ("acme cloud", "inv-1"),
        ] {
            assert!(
                save(tmp.path(), vendor, &invoice(id)).is_err(),
                "{vendor:?} {id:?}"
            );
        }
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);

        assert_eq!(money(4107), "41.07");
        assert_eq!(money(900), "9.00");
        assert_eq!(money(5), "0.05");
        assert_eq!(money(-320), "-3.20");
        assert_eq!(size(17), "17 bytes");
        assert_eq!(size(2048), "2 KB");
    }
}
