//! `mecha-vault`: the service, and the owner's command for it.
//!
//! The command is the vault's own binary and not a `mecha` subcommand:
//! nothing of mecha's links the code that opens a secret
//! (docs/VAULT-DESIGN.md §3).

mod tty;

use clap::{Parser, Subcommand};
use mecha_vault::client::Client;
use mecha_vault::service::{serve, Service};
use mecha_vault::{
    Handle, HostPattern, Key, Listed, NewEntry, Origin, Secret, Standing, Store, Use, MAX_SECRET,
};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

/// Where the service answers. Fixed, and never taken from the
/// environment: mecha clears a child's environment, so a path built from
/// a variable would point a relay at nothing.
const SOCKET: &str = "/run/mecha-vault/vault.sock";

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
    },
    /// Add an entry. The value is typed here, with echo off, and goes
    /// nowhere but the vault. It is not used until it is approved.
    Add {
        /// `<vendor>/<kind>`; kind is password, totp_seed, api_token or
        /// signing_key.
        handle: Handle,
        /// Where it may be used: `https://host`. A token takes one.
        #[arg(long = "origin", required = true)]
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
    },
    /// Approve an entry for use. Needs the owner's password: run with sudo.
    Approve { handle: Handle },
    /// Remove an entry. Needs the owner's password: run with sudo.
    Remove { handle: Handle },
    /// Every entry, and where it stands. Never a value.
    List,
    /// Whether an entry's value opens under this machine's key.
    Check { handle: Handle },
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
        } => serve_at(&socket, dir, key_file, owner_uid),
        Command::Add {
            handle,
            origins,
            account,
            uses,
            hops,
        } => {
            let entry = NewEntry {
                handle,
                username: account,
                origins,
                uses,
                hops,
            };
            // Reached first, so a vault that is not there is said before
            // the owner has typed a secret at nothing.
            let mut client = Client::connect(&socket).map_err(|e| e.to_string())?;
            let prompt = format!("Value for {} (it is not shown): ", entry.handle);
            let typed = tty::hidden(&prompt, MAX_SECRET).map_err(|e| e.to_string())?;
            let mut typed = typed;
            let secret = Secret::new(std::mem::take(&mut *typed)).map_err(|e| e.to_string())?;
            let added = client.add(&entry, &secret).map_err(|e| e.to_string())?;
            println!("Added {}.", added.handle);
            println!(
                "It is not used until it is approved: sudo mecha-vault approve {}",
                added.handle
            );
            Ok(())
        }
        Command::Approve { handle } => {
            needs_root("approve", &handle)?;
            let mut client = Client::connect(&socket).map_err(|e| e.to_string())?;
            let listed = find(&mut client, &handle)?;
            print!("{}", describe(&listed));
            let asked =
                tty::yes("Approve this entry for use? Type yes: ").map_err(|e| e.to_string())?;
            if !asked {
                return Err("not approved".into());
            }
            client
                .approve(&handle, &listed.entry.binding())
                .map_err(|e| e.to_string())?;
            println!("Approved {handle}.");
            Ok(())
        }
        Command::Remove { handle } => {
            needs_root("remove", &handle)?;
            let mut client = Client::connect(&socket).map_err(|e| e.to_string())?;
            let listed = find(&mut client, &handle)?;
            print!("{}", describe(&listed));
            let asked = tty::yes("Remove this entry and its value? Type yes: ")
                .map_err(|e| e.to_string())?;
            if !asked {
                return Err("not removed".into());
            }
            client.remove(&handle).map_err(|e| e.to_string())?;
            println!("Removed {handle}.");
            Ok(())
        }
        Command::List => {
            let mut client = Client::connect(&socket).map_err(|e| e.to_string())?;
            let listing = client.list().map_err(|e| e.to_string())?;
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
        Command::Check { handle } => {
            let mut client = Client::connect(&socket).map_err(|e| e.to_string())?;
            client.check(&handle).map_err(|e| e.to_string())?;
            println!("The value of {handle} opens with this machine's key.");
            Ok(())
        }
    }
}

/// Says to use sudo before the owner is asked anything. The service is
/// what refuses; this only spares a question whose answer would be thrown
/// away.
fn needs_root(verb: &str, handle: &Handle) -> Result<(), String> {
    // SAFETY: `geteuid` reads this process's user and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        Ok(())
    } else {
        Err(format!(
            "this needs the owner's password: sudo mecha-vault {verb} {handle}"
        ))
    }
}

fn find(client: &mut Client, handle: &Handle) -> Result<Listed, String> {
    let listing = client.list().map_err(|e| e.to_string())?;
    listing
        .entries
        .into_iter()
        .find(|listed| listed.entry.handle == *handle)
        .ok_or_else(|| format!("there is no entry {handle}"))
}

/// An entry as the owner reads it before approving: every field that
/// decides where the secret can go, and no value.
fn describe(listed: &Listed) -> String {
    let entry = &listed.entry;
    let mut out = format!("{}\n", entry.handle);
    let mut row = |label: &str, value: String| out.push_str(&format!("  {label:<12}{value}\n"));
    if let Some(account) = &entry.username {
        // Debug-quoted, so a name with odd characters cannot draw a line
        // of its own into what the owner is approving.
        row("account", format!("{account:?}"));
    }
    for origin in &entry.origins {
        row("used at", origin.to_string());
    }
    for request in &entry.uses {
        row("goes on", request.to_string());
    }
    for hop in &entry.hops {
        row(
            "may follow",
            format!("a redirect to {hop}, once, with nothing attached"),
        );
    }
    row("added", date(entry.added));
    row(
        "standing",
        match listed.standing {
            Standing::Unapproved => "not approved".into(),
            Standing::Changed => "made or changed after its approval; needs one again".into(),
            Standing::Approved { at, .. } => format!("approved {}", date(at)),
        },
    );
    row(
        "used",
        match listed.counters.last_used {
            None => "never".into(),
            Some(at) => format!("{} times, last {}", listed.counters.uses, date(at)),
        },
    );
    out
}

/// Seconds since the epoch as `2026-12-13 14:05 UTC`.
fn date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let (hour, minute) = ((secs % 86_400) / 3600, (secs % 3600) / 60);
    // Days to a civil date, after Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

fn serve_at(
    socket: &Path,
    dir: Option<PathBuf>,
    key_file: Option<PathBuf>,
    owner: u32,
) -> Result<(), String> {
    // The unit names both; the flags are for a machine without one.
    let dir = dir
        .or_else(|| std::env::var_os("STATE_DIRECTORY").map(PathBuf::from))
        .ok_or("no directory for the vault: give --dir, or run under the unit")?;
    let key_file = key_file
        .or_else(|| {
            std::env::var_os("CREDENTIALS_DIRECTORY").map(|d| PathBuf::from(d).join("vault.key"))
        })
        .ok_or("no key for the vault: give --key-file, or run under the unit")?;
    let key = Key::read(&key_file).map_err(|e| e.to_string())?;
    let store = Store::open(&dir, key).map_err(|e| e.to_string())?;
    let service = Arc::new(Service::new(store, owner)?);

    // A socket file left by a service that died is cleared. One that
    // answers is another vault, and two must not share a directory.
    if socket.exists() {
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
        let listener = tokio::net::UnixListener::bind(socket)
            .map_err(|e| format!("cannot listen at {}: {e}", socket.display()))?;
        // The owner and the group, and nobody else. Who is answered is
        // decided by the kernel's word on the caller, not by this; this
        // keeps other users from reaching the parser at all.
        std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o660))
            .map_err(|e| format!("cannot set the mode of {}: {e}", socket.display()))?;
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
        let served = serve(listener, service, stop).await;
        let _ = std::fs::remove_file(socket);
        served.map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_vault::{Counters, Entry, Method};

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
                "hops":["*.files.example.com"],"added":1797170700}"#,
            Standing::Unapproved,
        ));
        for shown in [
            "acme-cloud/api_token",
            "\"lab@example.org\"",
            "https://api.example.com",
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
                "username":"lab   standing  approved","origins":["https://login.example.com"],
                "uses":[],"hops":[],"added":0}"#,
            Standing::Changed,
        ));
        assert_eq!(text.lines().count(), 6, "{text}");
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
        for bad in [
            vec!["mecha-vault", "add", "acme-cloud/api_token"],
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
}
