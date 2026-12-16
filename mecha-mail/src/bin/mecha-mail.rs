//! `mecha-mail` — every configured mail/calendar account behind one
//! provider-neutral MCP surface. Default mode serves MCP over stdio;
//! the subcommands manage the account registry (`~/.mecha/mail/`).

use anyhow::{bail, Context, Result};
use clap::Parser;
use mecha_mail::accounts::{self, AccountEntry, Provider};
use mecha_mail::freebusy::{classify_partial, PartialCoverage};
use mecha_mail::unified::{FileRef, MailTools};
use mecha_mail::{google, mcp, microsoft, token, types};

/// The exit code for a **permanent** credential failure — a refresh token the
/// provider says is expired or revoked, which no retry ever fixes. Distinct
/// from the generic 1 so a systemd unit or a script can alert "re-auth
/// needed" instead of blind-retrying: the 2026-08-11 revocation failed a
/// two-minute timer identically for three days because nothing downstream
/// could tell this class from transient weather. 77 is sysexits' EX_NOPERM.
const EXIT_AUTH_REVOKED: u8 = 77;

#[derive(Parser, Debug)]
#[command(
    name = "mecha-mail",
    about = "All configured mail and calendar accounts as one MCP tool surface",
    after_help = "Exit codes: 77 means a stored refresh token is expired or revoked \
                  (permanent — run `mecha-mail auth <account> --provider <provider>`); \
                  `mecha-mail accounts` names the dead account."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand, Debug)]
enum Command {
    /// Apply global mail rules without a model.
    Rules {
        #[command(subcommand)]
        command: RulesCommand,
    },
    /// Sign an account in and add it to the registry.
    Auth {
        /// Account name the model will use (lowercase, digits, - and _).
        /// Asked for at a terminal when left out.
        name: Option<String>,
        /// google (loopback OAuth) or outlook (device code). Asked for at a
        /// terminal when left out.
        #[arg(long)]
        provider: Option<Provider>,
        /// OAuth client id (Google Desktop app / Entra application id).
        /// Env: GMAIL_CLIENT_ID / OUTLOOK_CLIENT_ID per provider. Without
        /// one, the whole client config is taken from this account's stored
        /// login, else from a configured sibling of the same provider — a
        /// second mailbox on the same app registration needs no flags.
        #[arg(long)]
        client_id: Option<String>,
        /// The Google Desktop client's pseudo-secret. Google only.
        /// Env: GMAIL_CLIENT_SECRET.
        #[arg(long)]
        client_secret: Option<String>,
        /// Entra directory (tenant) id. Outlook only.
        /// Env: OUTLOOK_TENANT_ID.
        #[arg(long)]
        tenant: Option<String>,
        /// Loopback port for the Google OAuth redirect.
        #[arg(long, default_value_t = google::auth::DEFAULT_REDIRECT_PORT)]
        port: u16,
        /// Do not listen: print the URL, and read back the address the
        /// browser landed on. The path for a machine you are only ssh'd
        /// into — no tunnel, no forwarded port, and the browser can be on
        /// any device. Google only; Outlook signs in with a device code,
        /// which already works headless.
        #[arg(long)]
        paste: bool,
        /// A Google Desktop client's downloaded JSON, in place of
        /// --client-id and --client-secret. Google only.
        #[arg(long, conflicts_with_all = ["client_id", "client_secret"])]
        client_json: Option<std::path::PathBuf>,
    },
    /// Download a span of mail for analysis — envelope and preview only.
    ///
    /// An operator command, deliberately not an MCP tool: the model has no
    /// business bulk-reading a year of mail, and a corpus verb on the tool
    /// surface would be one prompt away from being asked to.
    Corpus {
        /// Fetch mail received on or after this date, `YYYY-MM-DD`.
        #[arg(long)]
        since: String,
        /// One account. Omit to sweep every configured account.
        #[arg(long)]
        account: Option<String>,
    },
    /// Copy an existing mecha-google / mecha-outlook login into the registry.
    Import {
        /// Account name to register it under.
        name: String,
        /// Which legacy store to copy: google (~/.mecha/google) or outlook
        /// (~/.mecha/outlook).
        #[arg(long)]
        provider: Provider,
    },
    /// List configured accounts.
    Accounts,
    /// Set (or with no argument, show) the default account for new mail and
    /// events sent without an explicit account.
    Default {
        name: Option<String>,
        /// Set the default for outgoing mail only, leaving the calendar's
        /// alone. With neither flag the general default moves, which is what
        /// this verb has always done.
        #[arg(long)]
        mail: bool,
        /// Set the default for new calendar events only.
        #[arg(long)]
        calendar: bool,
    },
    /// Merged busy intervals across every account, as data. Built for the
    /// slot-refresh pipeline (`mecha-mail freebusy --json | …`), which is a
    /// scheduled command with no model in it — so unlike the MCP surface,
    /// this fails when any account is *transiently* unreadable: a mailbox
    /// that could not be read is not a mailbox with free time, and a booking
    /// page built from a partial answer offers strangers slots the user does
    /// not have. A permanently *revoked* login is the one exception —
    /// already alarmed via its auth_error.json marker, `mecha doctor` and
    /// exit 77, and never fixed by waiting — so its calendar is skipped with
    /// a loud stderr warning instead of halting slot publishing for days.
    Freebusy {
        /// Days ahead to query, starting now.
        #[arg(long, default_value_t = 60)]
        days: u32,
        /// Window start, RFC 3339 (with --to, replaces --days).
        #[arg(long, requires = "to")]
        from: Option<String>,
        /// Window end, RFC 3339.
        #[arg(long, requires = "from")]
        to: Option<String>,
        /// Query one account instead of all of them.
        #[arg(long)]
        account: Option<String>,
        /// Machine-readable output (the pipeline contract).
        #[arg(long)]
        json: bool,
    },
    /// Every account's calendars with their events in a window, as data.
    /// What the web app's calendar page reads: deterministic, no model, and
    /// unlike `freebusy` a partial answer is an answer — an account or a
    /// calendar that could not be read is in the output with its `error`,
    /// because a page can show "could not read" where a slot pipeline could
    /// only publish wrong free time. Always JSON.
    Events {
        /// Window start, RFC 3339.
        #[arg(long)]
        from: String,
        /// Window end, RFC 3339.
        #[arg(long)]
        to: String,
        /// A calendar to list and not read: its account, then its id. May
        /// be given more than once. The row comes back `skipped`.
        #[arg(long, num_args = 2, allow_hyphen_values = true, value_names = ["ACCOUNT", "CALENDAR_ID"], action = clap::ArgAction::Append)]
        skip: Vec<String>,
    },
    /// The owner's own create, change or delete of one calendar event: the
    /// web app's calendar page calls it, and nothing else does. The request
    /// is JSON on stdin (`unified::OwnerEdit`), so a title is never an
    /// argument; the answer is JSON. Deterministic, no model. It may name
    /// guests, whom the provider invites at once.
    Event,
    /// Turn drained booking records into calendar events. The inbound
    /// sibling of `freebusy`: deterministic, no model, run by the drain
    /// timer. Idempotent against `~/.mecha/mail/bookings.jsonl` — a record
    /// already ledgered is skipped, so re-running after a partial failure
    /// picks up exactly where it stopped.
    Bookings {
        /// The drained-request store. Defaults to `~/.mecha/requests`.
        #[arg(long)]
        requests: Option<std::path::PathBuf>,
        /// The account whose calendar gets the events. Defaults to the
        /// configured default account.
        #[arg(long)]
        account: Option<String>,
        /// Report what would be created, creating nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Do what a meeting poll is owed: mail each person their own link,
    /// send the one nudge the sweep queued, and create the event for a
    /// clean winner — from the owner's account, with everyone as attendee.
    /// The mail-and-calendar half of `factory-publish polls sweep`, on the
    /// same timer; it decides nothing. Idempotent against
    /// `~/.mecha/mail/polls.jsonl`.
    Polls {
        /// The poll records. Defaults to `~/.mecha/factory/polls`.
        #[arg(long)]
        records: Option<std::path::PathBuf>,
        /// The account to send and book from when a record names none.
        /// Defaults to the configured default account.
        #[arg(long)]
        account: Option<String>,
        /// Report what is due, doing nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// What a thread's messages carry, as JSON: per message, oldest first,
    /// its attachments by the number a thread read shows and the pictures
    /// its body shows from inside it. For the web app's mail reader, which
    /// is the owner looking at their own mail; no model is in it.
    Files {
        thread: String,
        #[arg(long)]
        account: Option<String>,
    },
    /// Who a staged reply would reach, as JSON: `to` and `cc` as
    /// addresses, the message it answers, and where that message asks for
    /// replies when that is not its sender. For the web app's review of a
    /// reply before the owner releases it; no model is in it. The flags
    /// are the staged reply's own arguments.
    ReplyRecipients {
        thread: String,
        #[arg(long)]
        account: Option<String>,
        /// The message answered, by the id a thread read shows. The
        /// newest when omitted, as the reply itself chooses.
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        reply_all: bool,
        #[arg(long)]
        from_only: bool,
    },
    /// One message's tables as JSON: each table's rows, each row's cells
    /// as text, with who sent it, when, and the SHA-256 of its body. For
    /// the web app's page that marks a mail as a month's card statement;
    /// the message is read by code and by no model. `--message` picks
    /// one of a longer thread, by the id a thread read shows.
    Tables {
        thread: String,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        message: Option<String>,
    },
    /// One of a thread's files to standard output: a line of JSON (`name`,
    /// `mime_type`, `size`), then the bytes. `--number` for an attachment,
    /// or `--message` and `--picture` (both counted from 0, as `files`
    /// lists them) for a picture inside a message.
    File {
        thread: String,
        #[arg(long)]
        account: Option<String>,
        #[arg(long, conflicts_with_all = ["message", "picture"])]
        number: Option<usize>,
        #[arg(long, requires = "picture")]
        message: Option<usize>,
        #[arg(long, requires = "message")]
        picture: Option<usize>,
    },
    /// Serve MCP over stdio (the default when no subcommand is given).
    Serve,
}

#[derive(clap::Subcommand, Debug)]
enum RulesCommand {
    /// Match a header rule against 30 days across all folders. Always read-only.
    Test {
        rule: String,
        #[arg(long)]
        account: Option<String>,
        /// Machine report (also the default for compatibility).
        #[arg(long)]
        json: bool,
    },
    /// Restore a completed mailbox action by its exact ledger row id.
    Undo { row_id: String },
    /// Execute the timer pass (default), or work owed after classification.
    Apply {
        #[arg(long, conflicts_with = "after_classify")]
        headers: bool,
        #[arg(long)]
        after_classify: bool,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        dry_run: bool,
        /// Plan only the named rules (repeatable; requires --dry-run).
        #[arg(long = "rule", requires = "dry_run")]
        rules: Vec<String>,
    },
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    mecha_mail::init_tracing();
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::ExitCode::from(exit_code_for(&e))
        }
    }
}

/// Permanent credential death exits distinctly; everything else is a 1.
/// Keyed on the sentinel because by the time an error reaches here it has
/// crossed the fan-out's string boundary — the typed variant does not
/// survive, the phrase does, and a test in `types.rs` pins the two together.
fn exit_code_for(e: &anyhow::Error) -> u8 {
    if format!("{e:#}").contains(mecha_mail::types::AUTH_REVOKED) {
        EXIT_AUTH_REVOKED
    } else {
        1
    }
}

async fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Some(Command::Rules {
            command:
                RulesCommand::Apply {
                    headers: _,
                    after_classify,
                    account,
                    dry_run,
                    rules,
                },
        }) => mecha_mail::rules::apply(account.as_deref(), after_classify, dry_run, rules).await,
        Some(Command::Rules {
            command:
                RulesCommand::Test {
                    rule,
                    account,
                    json: _,
                },
        }) => mecha_mail::rules::test(&rule, account.as_deref()).await,
        Some(Command::Rules {
            command: RulesCommand::Undo { row_id },
        }) => mecha_mail::rules::undo(&row_id).await,
        Some(Command::Auth {
            name,
            provider,
            client_id,
            client_secret,
            tenant,
            port,
            paste,
            client_json,
        }) => {
            auth(
                name,
                provider,
                OwnClient {
                    id: client_id,
                    secret: client_secret,
                    tenant,
                    json: client_json,
                },
                port,
                paste,
            )
            .await
        }
        Some(Command::Corpus { since, account }) => corpus(&since, account.as_deref()).await,
        Some(Command::Import { name, provider }) => import(name, provider),
        Some(Command::Accounts) => list_accounts(),
        Some(Command::Default {
            name,
            mail,
            calendar,
        }) => set_default(name, mail, calendar),
        Some(Command::Freebusy {
            days,
            from,
            to,
            account,
            json,
        }) => freebusy(days, from, to, account, json).await,
        Some(Command::Events { from, to, skip }) => events(&from, &to, &skip).await,
        Some(Command::Event) => event().await,
        Some(Command::Bookings {
            requests,
            account,
            dry_run,
        }) => bookings(requests, account, dry_run).await,
        Some(Command::Polls {
            records,
            account,
            dry_run,
        }) => polls(records, account, dry_run).await,
        Some(Command::Files { thread, account }) => {
            let listing = MailTools::load()?
                .thread_files(account.as_deref(), &thread)
                .await
                .map_err(anyhow::Error::msg)?;
            println!("{listing}");
            Ok(())
        }
        Some(Command::ReplyRecipients {
            thread,
            account,
            message,
            reply_all,
            from_only,
        }) => {
            let addressing = MailTools::load()?
                .reply_addressing(
                    account.as_deref(),
                    &thread,
                    message.as_deref(),
                    reply_all,
                    from_only,
                )
                .await
                .map_err(anyhow::Error::msg)?;
            println!("{addressing}");
            Ok(())
        }
        Some(Command::Tables {
            thread,
            account,
            message,
        }) => {
            let tables = MailTools::load()?
                .message_tables(account.as_deref(), &thread, message.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            println!("{tables}");
            Ok(())
        }
        Some(Command::File {
            thread,
            account,
            number,
            message,
            picture,
        }) => {
            use std::io::Write as _;
            let which = match (number, message, picture) {
                (Some(number), _, _) => FileRef::Attachment(number),
                (None, Some(message), Some(picture)) => FileRef::Picture { message, picture },
                _ => bail!("pass --number, or --message and --picture"),
            };
            let file = MailTools::load()?
                .thread_file(account.as_deref(), &thread, which)
                .await
                .map_err(anyhow::Error::msg)?;
            let mut out = std::io::stdout().lock();
            writeln!(
                out,
                "{}",
                serde_json::json!({
                    "name": file.name,
                    "mime_type": file.mime_type,
                    "size": file.bytes.len(),
                })
            )?;
            out.write_all(&file.bytes)?;
            out.flush()?;
            Ok(())
        }
        Some(Command::Serve) | None => mcp::serve(MailTools::load()?).await,
    }
}

/// The freebusy scope for a booking's re-verify: every account, regardless
/// of which one the event lands on. A slot free on the landing calendar but
/// busy on another is exactly the collision the re-verify exists to catch,
/// so the answer is `None` (fan out) for any input — the parameter exists to
/// make that contract testable against the recorded regression, where this
/// decision returned the event's account and cross-account collisions
/// double-booked silently.
fn reverify_scope(_event_account: Option<&str>) -> Option<&str> {
    None
}

async fn bookings(
    requests: Option<std::path::PathBuf>,
    account: Option<String>,
    dry_run: bool,
) -> Result<()> {
    use mecha_mail::bookings as bk;

    // mecha's store, found by mecha's rule — `$MECHA_HOME` first — as
    // `frontdoor` writes it; `dirs::home_dir()` here ignored an isolated
    // home and swept a directory the drain never wrote.
    let requests = match requests {
        Some(dir) => dir,
        None => mecha_mail::polls::mecha_home()?.join("requests"),
    };
    if !requests.is_dir() {
        // An absent store is "nothing drained yet", not a broken setup —
        // this runs on a timer that must not cry wolf.
        println!("no request store at {}; nothing to do", requests.display());
        return Ok(());
    }
    let ledger = bk::ledger_path()?;
    // One sweep at a time, and the lock comes before the ledger read it
    // protects: the drain loop and the fifteen-minute timer both run this,
    // and two readers who each saw "not handled" would each create the
    // event. Blocking, not try: the other sweep finishes in seconds and
    // whoever waited picks up whatever it did not.
    let _sweep = bk::lock_sweep(&ledger)?;
    let done = bk::handled(&ledger);
    let waiting: Vec<_> = bk::scan(&requests)?
        .into_iter()
        .filter(|b| !done.contains(&b.booking_id))
        .collect();

    if dry_run {
        println!("{} booking(s) would get events:", waiting.len());
        for booking in &waiting {
            let (title, _) = bk::event_text(booking);
            println!("  #{:<4} {}  {}", booking.seq, booking.start, title);
        }
        let cancels = bk::scan_cancellations(&requests)?
            .into_iter()
            .filter(|(_, id)| !bk::cancelled(&ledger).contains(id))
            .count();
        let reminders = bk::reminders_due(
            &bk::scan(&requests)?,
            &bk::entries(&ledger),
            chrono::Utc::now(),
        );
        println!(
            "{cancels} cancellation(s) pending, {} reminder(s) due",
            reminders.len()
        );
        return Ok(());
    }

    let tools = MailTools::load()?;
    if waiting.is_empty() {
        println!("no new bookings");
    }
    // Resolve where the events will land once, before any is created — and
    // only when something is waiting, so a sweep with nothing to create
    // never fails over an unset default.
    let event_account = match waiting.is_empty() {
        true => None,
        false => Some(
            tools
                .create_account_name(account.as_deref())
                .map_err(|e| anyhow::anyhow!(e))
                .context("resolving the account for booking events")?,
        ),
    };
    let mut created = 0usize;
    for booking in &waiting {
        // Re-verify against *live* freebusy before creating anything: the
        // box sold this slot from a cache up to minutes old, and home
        // always holds fresher truth. An event that landed directly on a
        // calendar meanwhile makes this a collision — parked loudly for a
        // human, never silently double-booked. Fail-closed like the slot
        // pipeline: an unreadable calendar is never a free one.
        //
        // A fan-out over EVERY account, never just the one the event lands
        // on: a slot free on the landing calendar but busy on another is
        // exactly the collision this check exists to catch, and scoping the
        // read to one account silently dropped that. The dead-token incident
        // the scoping once answered (one revoked refresh token blocked every
        // booking for three days) is answered by classification instead: a
        // failure carrying the AUTH_REVOKED sentinel is permanent — the
        // human is already alerted via the marker, doctor and exit 77 — so
        // that account's calendar is skipped loudly and the booking
        // proceeds on the rest. Any other failure stays fail-closed and
        // defers the booking: transient errors recover, revoked ones never
        // do.
        let (start, end) = (
            chrono::DateTime::parse_from_rfc3339(&booking.start)
                .with_context(|| format!("booking {} start", booking.booking_id))?
                .with_timezone(&chrono::Utc),
            chrono::DateTime::parse_from_rfc3339(&booking.end)
                .with_context(|| format!("booking {} end", booking.booking_id))?
                .with_timezone(&chrono::Utc),
        );
        let (busy, failures) = tools
            .freebusy(
                &booking.start,
                &booking.end,
                reverify_scope(event_account.as_deref()),
            )
            .await
            .map_err(|e| anyhow::anyhow!(e))
            .with_context(|| format!("re-verifying booking {}", booking.booking_id))?;
        // `freebusy` returned Ok, so at least one account was readable — an
        // all-failed fan-out is its Err path, which `?` above propagates and
        // the sentinel-keyed exit code turns into 77 when every login is
        // revoked.
        match classify_partial(true, &failures) {
            PartialCoverage::SkipRevoked(revoked) => {
                for failure in &revoked {
                    eprintln!(
                        "WARNING: {failure} — permanently revoked login; skipping that \
                         account's calendar in booking {}'s collision check until it is \
                         re-authenticated",
                        booking.booking_id
                    );
                }
            }
            PartialCoverage::Defer(failures) | PartialCoverage::AllRevoked(failures) => {
                anyhow::bail!(
                    "refusing to create an event for booking {} without full freebusy:\n{}",
                    booking.booking_id,
                    failures.join("\n")
                );
            }
        }
        if bk::busy_overlaps(&busy, start, end) {
            bk::append(
                &ledger,
                &bk::LedgerEntry {
                    booking_id: booking.booking_id.clone(),
                    event_id: String::new(),
                    account: String::new(),
                    seq: booking.seq,
                    created_at: chrono::Utc::now()
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    action: "conflict".into(),
                },
            )?;
            eprintln!(
                "CONFLICT: booking #{} ({}, {} – {}) overlaps something now on the \
                 calendar — no event created, no invite sent. Resolve by hand: \
                 the visitor has a confirmation page but no invite.",
                booking.seq, booking.name, booking.start, booking.end
            );
            continue;
        }
        let (title, description) = bk::event_text(booking);
        // The resolved name, not the raw flag: one resolution, made before
        // the loop, decides where every event lands.
        let (account_name, event_id) = tools
            .create_event_invite(
                event_account.as_deref(),
                &title,
                &description,
                &booking.start,
                &booking.end,
                booking.email.as_deref(),
            )
            .await
            .map_err(|e| anyhow::anyhow!(e))
            // Named, because the fix differs per booking: the ledger holds
            // what already succeeded, and a re-run resumes here.
            .with_context(|| {
                format!("booking {} (request #{})", booking.booking_id, booking.seq)
            })?;
        bk::append(
            &ledger,
            &bk::LedgerEntry {
                booking_id: booking.booking_id.clone(),
                event_id: event_id.clone(),
                account: account_name.clone(),
                seq: booking.seq,
                created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                action: "created".into(),
            },
        )?;
        created += 1;
        println!(
            "✓ #{} {} → event {event_id} on `{account_name}`",
            booking.seq, title
        );
    }
    if created > 0 {
        println!("{created} event(s) created");
    }
    cancel_drained(&tools, &requests, &ledger).await?;
    remind_due(&tools, &requests, &ledger).await
}

/// The other direction: cancellation records become event deletions,
/// through the ledger's booking→event join, with the provider mailing the
/// retraction. A cancellation whose event was never created (the create
/// failed and was never retried, or predates the ledger) is closed with an
/// empty event id rather than retried forever — the calendar holds nothing
/// to remove, and the record said so.
async fn cancel_drained(
    tools: &MailTools,
    requests: &std::path::Path,
    ledger: &std::path::Path,
) -> Result<()> {
    use mecha_mail::bookings as bk;

    let done = bk::cancelled(ledger);
    let created: std::collections::HashMap<String, bk::LedgerEntry> = bk::entries(ledger)
        .into_iter()
        .filter(|e| e.action == "created")
        .map(|e| (e.booking_id.clone(), e))
        .collect();
    let waiting: Vec<(i64, String)> = bk::scan_cancellations(requests)?
        .into_iter()
        .filter(|(_, id)| !done.contains(id))
        .collect();
    if waiting.is_empty() {
        return Ok(());
    }
    let mut removed = 0usize;
    for (seq, booking_id) in &waiting {
        let entry = created.get(booking_id);
        if let Some(entry) = entry {
            tools
                .delete_event_quiet(&entry.account, &entry.event_id)
                .await
                .map_err(|e| anyhow::anyhow!(e))
                .with_context(|| format!("cancelling booking {booking_id}"))?;
            removed += 1;
            println!(
                "✗ #{seq} booking {booking_id} → event {} withdrawn from `{}`",
                entry.event_id, entry.account
            );
        } else {
            println!("· #{seq} booking {booking_id} cancelled, but no event was ever created");
        }
        bk::append(
            ledger,
            &bk::LedgerEntry {
                booking_id: booking_id.clone(),
                event_id: entry.map(|e| e.event_id.clone()).unwrap_or_default(),
                account: entry.map(|e| e.account.clone()).unwrap_or_default(),
                seq: *seq,
                created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                action: "cancelled".into(),
            },
        )?;
    }
    if removed > 0 {
        println!("{removed} event(s) withdrawn");
    }
    Ok(())
}

/// One tick of the meeting polls' mail-and-calendar half.
///
/// Each job is checked against the ledger, done, ledgered, and written into
/// the record — in that order, so a crash between any two steps is repaired
/// by the next tick rather than repeated. One failed job stops only its
/// own record: a bad address on one poll must not hold up another's
/// booking.
async fn polls(
    records: Option<std::path::PathBuf>,
    account: Option<String>,
    dry_run: bool,
) -> Result<()> {
    use mecha_mail::polls as pl;

    let dir = match records {
        Some(dir) => dir,
        None => pl::records_dir()?,
    };
    if !dir.is_dir() {
        println!("no poll records at {}; nothing to do", dir.display());
        return Ok(());
    }
    let ledger = pl::ledger_path()?;
    let _sweep = mecha_mail::bookings::lock_sweep(&ledger)?;
    let entries = pl::entries(&ledger);
    let done: std::collections::BTreeSet<_> = entries
        .iter()
        .map(|e| (e.poll_id.clone(), e.name.clone(), e.action.clone()))
        .collect();
    let (mut records, problems) = pl::scan(&dir)?;
    for problem in &problems {
        eprintln!("unreadable: {problem}");
    }
    // What the ledger says went but the record never learned — a tick that
    // sent and could not write — is repaired first, over every record.
    for record in records.iter_mut() {
        if pl::reconcile(record, &entries) {
            if dry_run {
                println!("{}: record would catch up with the ledger", record.poll_id);
                continue;
            }
            match pl::save(record) {
                Ok(()) => println!("{}: record caught up with the ledger", record.poll_id),
                Err(e) => eprintln!("{}: writing the record — {e:#}", record.poll_id),
            }
        }
    }

    let owed: Vec<(pl::PollRecord, Vec<pl::Job>)> = records
        .into_iter()
        .map(|r| {
            let jobs: Vec<_> = pl::jobs_due(&r)
                .into_iter()
                .filter(|j| !done.contains(&pl::job_key(&r.poll_id, j)))
                .collect();
            (r, jobs)
        })
        .filter(|(_, jobs)| !jobs.is_empty())
        .collect();

    if dry_run {
        for (record, jobs) in &owed {
            for job in jobs {
                match job {
                    pl::Job::Invite(p) => {
                        println!("{}: invite {} <{}>", record.poll_id, p.name, p.email)
                    }
                    pl::Job::Nudge(p) => {
                        println!("{}: nudge {} <{}>", record.poll_id, p.name, p.email)
                    }
                    pl::Job::Book { start, end } => {
                        println!("{}: book {start} – {end}", record.poll_id)
                    }
                }
            }
        }
        if owed.is_empty() {
            println!("nothing due");
        }
        return Ok(());
    }
    if owed.is_empty() {
        println!("nothing due");
        return Ok(());
    }

    let tools = MailTools::load()?;
    let now = || chrono::Utc::now();
    // Every failure's text, kept: the aggregate at the end carries them, so
    // a revoked-token sentinel inside one still reaches `exit_code_for` —
    // swallowed into a count, `mecha-mail polls` could never exit 77.
    let mut errors: Vec<String> = Vec::new();
    let stamp =
        |at: chrono::DateTime<chrono::Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut failures = 0usize;
    for (mut record, jobs) in owed {
        let named = record
            .account()
            .map(str::to_string)
            .or_else(|| account.clone());
        // Two defaults, resolved only when a job needs each: a message leaves
        // from the mail default like every other send in this crate, the
        // event lands on the calendar default like every other booking — and
        // a record with only invitations owed must not fail over an unset
        // calendar default.
        let needs_mail = jobs.iter().any(|j| !matches!(j, pl::Job::Book { .. }));
        let needs_calendar = jobs.iter().any(|j| matches!(j, pl::Job::Book { .. }));
        let resolve = |what: &str, r: Result<String, String>| match r {
            Ok(name) => Ok(name),
            Err(e) => Err(format!("no account to {what} from — {e}")),
        };
        let mail_from = if needs_mail {
            resolve("send", tools.send_account_name(named.as_deref()))
        } else {
            Ok(String::new())
        };
        let calendar_from = if needs_calendar {
            resolve("book", tools.create_account_name(named.as_deref()))
        } else {
            Ok(String::new())
        };
        let (mail_from, calendar_from) = match (mail_from, calendar_from) {
            (Ok(m), Ok(c)) => (m, c),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("{}: {e}", record.poll_id);
                errors.push(format!("{}: {e}", record.poll_id));
                failures += 1;
                continue;
            }
        };
        let mut nudged: Vec<String> = Vec::new();
        for name in pl::unresolvable_nudges(&record) {
            eprintln!(
                "{}: a nudge is queued for `{name}`, who is not on the record — not sent, \
                 and kept in the queue",
                record.poll_id
            );
        }
        for job in &jobs {
            let outcome: Result<()> = async {
                match job {
                    pl::Job::Invite(person) | pl::Job::Nudge(person) => {
                        let is_nudge = matches!(job, pl::Job::Nudge(_));
                        let life = record.lifecycle();
                        let template = |key: &str, fallback: &str| {
                            life[key]
                                .as_str()
                                .filter(|t| !t.trim().is_empty())
                                .unwrap_or(fallback)
                                .to_string()
                        };
                        let vars = record.vars(person);
                        let subject = pl::render(&template("subject", pl::DEFAULT_SUBJECT), &vars);
                        let subject = if is_nudge { format!("Reminder: {subject}") } else { subject };
                        let body = pl::render(
                            &if is_nudge {
                                template("nudge", pl::DEFAULT_NUDGE)
                            } else {
                                template("invitation", "")
                            },
                            &vars,
                        );
                        anyhow::ensure!(
                            !body.is_empty() && !person.url.is_empty(),
                            "{} has no invitation text or no link; nothing to send",
                            person.name
                        );
                        tools
                            .send_mail_quiet(&mail_from, &person.email, &subject, &body)
                            .await
                            .map_err(|e| anyhow::anyhow!(e))?;
                        let at = now();
                        pl::append(
                            &ledger,
                            &pl::LedgerEntry {
                                poll_id: record.poll_id.clone(),
                                name: person.name.clone(),
                                action: if is_nudge { "nudged" } else { "invited" }.into(),
                                event_id: String::new(),
                                account: mail_from.clone(),
                                at: stamp(at),
                            },
                        )?;
                        if is_nudge {
                            nudged.push(person.name.clone());
                        } else {
                            pl::mark_invited(&mut record, &person.name, at);
                        }
                        println!(
                            "✉ {}: {} {} <{}> from `{mail_from}`",
                            record.poll_id,
                            if is_nudge { "nudged" } else { "invited" },
                            person.name,
                            person.email
                        );
                    }
                    pl::Job::Book { start, end } => {
                        // Re-verify against live freebusy, as a booking is:
                        // the poll ran for days, and the owner may have
                        // accepted something into this slot meanwhile.
                        let (s, e) = (
                            chrono::DateTime::parse_from_rfc3339(start)?.with_timezone(&chrono::Utc),
                            chrono::DateTime::parse_from_rfc3339(end)?.with_timezone(&chrono::Utc),
                        );
                        let (busy, partial) = tools
                            .freebusy(start, end, None)
                            .await
                            .map_err(|e| anyhow::anyhow!(e))
                            .context("re-verifying the winning slot")?;
                        // `freebusy` returned Ok, so at least one account was
                        // readable — an all-failed fan-out is its Err path,
                        // propagated above. Same contract as the bookings
                        // sweep's two call sites.
                        match classify_partial(true, &partial) {
                            PartialCoverage::SkipRevoked(revoked) => {
                                for failure in &revoked {
                                    eprintln!("WARNING: {failure} — revoked login skipped in the collision check");
                                }
                            }
                            PartialCoverage::Defer(f) | PartialCoverage::AllRevoked(f) => {
                                anyhow::bail!("refusing to book without full freebusy:\n{}", f.join("\n"));
                            }
                        }
                        if mecha_mail::bookings::busy_overlaps(&busy, s, e) {
                            let reason = "your calendar now has something at that time";
                            pl::mark_conflict(&mut record, reason);
                            pl::append(
                                &ledger,
                                &pl::LedgerEntry {
                                    poll_id: record.poll_id.clone(),
                                    name: String::new(),
                                    action: "conflict".into(),
                                    event_id: String::new(),
                                    account: calendar_from.clone(),
                                    at: stamp(now()),
                                },
                            )?;
                            eprintln!(
                                "CONFLICT: {} — {reason}; no event created, the pick is yours",
                                record.poll_id
                            );
                            return Ok(());
                        }
                        let (title, description) = pl::event_text(&record);
                        let attendees: Vec<String> =
                            record.people.iter().map(|p| p.email.clone()).collect();
                        let (account_name, event_id) = tools
                            .create_event_with_attendees(
                                Some(&calendar_from),
                                &title,
                                &description,
                                start,
                                end,
                                &attendees,
                            )
                            .await
                            .map_err(|e| anyhow::anyhow!(e))?;
                        let at = now();
                        pl::append(
                            &ledger,
                            &pl::LedgerEntry {
                                poll_id: record.poll_id.clone(),
                                name: String::new(),
                                action: "booked".into(),
                                event_id: event_id.clone(),
                                account: account_name.clone(),
                                at: stamp(at),
                            },
                        )?;
                        pl::mark_booked(&mut record, &event_id, &account_name, at);
                        println!(
                            "✓ {}: booked {start} → event {event_id} on `{account_name}`, {} attendee(s)",
                            record.poll_id,
                            attendees.len()
                        );
                    }
                }
                Ok(())
            }
            .await;
            if let Err(e) = outcome {
                eprintln!("{}: {e:#}", record.poll_id);
                errors.push(format!("{}: {e:#}", record.poll_id));
                failures += 1;
                // The next job on this record, not the next record: a dead
                // address must not starve everyone sorted after it.
                continue;
            }
        }
        // The names that went leave the queue — whether or not another
        // failed; a failed one stays due, and the ledger keeps the sent
        // ones from repeating.
        if !nudged.is_empty() {
            pl::mark_nudged(&mut record, &nudged, now());
        }
        // A write that fails is this record's failure, counted like the
        // others; the ledger already holds what went, so the next tick
        // repairs the record rather than repeating the sends.
        if let Err(e) = pl::save(&record) {
            eprintln!("{}: writing the record — {e:#}", record.poll_id);
            errors.push(format!("{}: writing the record — {e:#}", record.poll_id));
            failures += 1;
        }
    }
    if failures > 0 {
        bail!(
            "{failures} job(s) failed; the rest are ledgered and will not repeat:\n{}",
            errors.join("\n")
        );
    }
    Ok(())
}

/// Reminders, from the same sweep: templated, from the user's own account
/// (the one that made the event), each tier fired once and remembered in
/// the ledger. Runs on the same timers as everything else here — the
/// 15-minute slot refresh gives the 1-hour tier its resolution.
async fn remind_due(
    tools: &MailTools,
    requests: &std::path::Path,
    ledger: &std::path::Path,
) -> Result<()> {
    use mecha_mail::bookings as bk;

    let entries = bk::entries(ledger);
    let bookings = bk::scan(requests)?;
    let due = bk::reminders_due(&bookings, &entries, chrono::Utc::now());
    if due.is_empty() {
        return Ok(());
    }
    let account_of: std::collections::HashMap<&str, &bk::LedgerEntry> = entries
        .iter()
        .filter(|e| e.action == "created")
        .map(|e| (e.booking_id.as_str(), e))
        .collect();
    let tz = mecha_mail::time::configured_zone();
    for (booking, action) in &due {
        let Some(entry) = account_of.get(booking.booking_id.as_str()) else {
            continue;
        };
        let Some(to) = booking.email.as_deref() else {
            continue;
        };
        let when = mecha_mail::time::in_zone(&booking.start, tz);
        let manage = booking
            .manage_url
            .as_deref()
            .map(|url| format!("\n\nNeed to change or cancel? {url}"))
            .unwrap_or_default();
        tools
            .send_mail_quiet(
                &entry.account,
                to,
                &format!("Reminder: your meeting on {when}"),
                &format!("A reminder that your meeting is coming up: **{when}**.{manage}"),
            )
            .await
            .map_err(|e| anyhow::anyhow!(e))
            .with_context(|| format!("reminding booking {}", booking.booking_id))?;
        bk::append(
            ledger,
            &bk::LedgerEntry {
                booking_id: booking.booking_id.clone(),
                event_id: entry.event_id.clone(),
                account: entry.account.clone(),
                seq: booking.seq,
                created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                action: (*action).to_string(),
            },
        )?;
        println!("⏰ #{} {action} → {to}", booking.seq);
    }
    Ok(())
}

/// `mecha-mail event`: one `OwnerEdit` from stdin to the provider.
async fn event() -> Result<()> {
    let mut raw = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut raw)?;
    let request: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| anyhow::anyhow!("the request is not JSON: {e}"))?;
    let edit = mecha_mail::unified::OwnerEdit::parse(&request).map_err(|e| anyhow::anyhow!(e))?;
    let done = MailTools::load()?
        .owner_event_write(&edit)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    println!("{done}");
    Ok(())
}

/// `mecha-mail events`: the window's rows on stdout. Both bounds must be
/// instants: a bare date would get each provider's own reading of it, and
/// the two differ. Which zone a day is drawn in is the caller's to say; the
/// stamps here are UTC instants and bare dates (`window_stamp`).
async fn events(from: &str, to: &str, skip: &[String]) -> Result<()> {
    for (name, stamp) in [("--from", from), ("--to", to)] {
        if chrono::DateTime::parse_from_rfc3339(stamp).is_err() {
            bail!("{name} must be RFC 3339 (2026-08-10T00:00:00Z), got `{stamp}`");
        }
    }
    let tools = MailTools::load()?;
    // clap hands `--skip A B --skip C D` over flat, two at a time.
    let skip: Vec<(String, String)> = skip
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[account, calendar]| (account.clone(), calendar.clone()))
        .collect();
    let accounts = tools
        .calendar_window(from, to, &skip)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    println!(
        "{}",
        serde_json::json!({
            "time_min": from,
            "time_max": to,
            "accounts": accounts,
        })
    );
    Ok(())
}

async fn freebusy(
    days: u32,
    from: Option<String>,
    to: Option<String>,
    account: Option<String>,
    json: bool,
) -> Result<()> {
    let now = chrono::Utc::now();
    let stamp =
        |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let (time_min, time_max) = match (from, to) {
        (Some(from), Some(to)) => (from, to),
        _ => (
            stamp(now),
            stamp(now + chrono::Duration::days(i64::from(days))),
        ),
    };

    let tools = MailTools::load()?;
    let (busy, failures) = tools
        .freebusy(&time_min, &time_max, account.as_deref())
        .await
        .map_err(|e| anyhow::anyhow!(e))?;

    // Fail closed on anything transient: an unreadable account is not a
    // free one, and `--account` scopes the query when partial coverage is
    // genuinely wanted. A permanently *revoked* login is classified out of
    // that rule — no amount of waiting recovers it, its outage is already
    // alarmed via the marker, doctor and exit 77, and refusing over it
    // halts slot publishing for days — so it is skipped with a loud stderr
    // warning instead (stdout keeps the pipeline contract). An all-revoked
    // registry never reaches here: the fan-out itself errors, and the
    // sentinel-keyed exit code makes that a 77.
    match classify_partial(true, &failures) {
        PartialCoverage::SkipRevoked(revoked) => {
            for failure in &revoked {
                eprintln!(
                    "WARNING: {failure} — permanently revoked login; its busy time is \
                     missing from this answer until the account is re-authenticated"
                );
            }
        }
        PartialCoverage::Defer(failures) | PartialCoverage::AllRevoked(failures) => {
            bail!(
                "refusing a partial answer — busy time would be missing:\n{}",
                failures.join("\n")
            );
        }
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "generated_at": stamp(now),
                "time_min": time_min,
                "time_max": time_max,
                "busy": busy,
            }))?
        );
    } else {
        let tz = mecha_mail::time::configured_zone();
        println!("busy {time_min} → {time_max} ({} intervals)", busy.len());
        for iv in &busy {
            let render =
                |t: &chrono::DateTime<chrono::Utc>| mecha_mail::time::in_zone(&t.to_rfc3339(), tz);
            println!("  {} — {}", render(&iv.start), render(&iv.end));
        }
    }
    Ok(())
}

/// Where a downloaded corpus lives: `~/.mecha/mail-corpus/<account>.jsonl`.
///
/// Its own root rather than the triage store or `~/.mecha/work/`. Not the
/// triage store, because a year of mail would drown the queue that store
/// exists to *be*. Not `work/`, because retention sweeps that and a corpus
/// is the one mail artefact meant to persist and be re-analysed.
///
/// JSONL rather than one file per thread: this is a bulk analytical dataset,
/// not a queue, and twenty thousand small files is a directory nobody can
/// open.
fn corpus_dir() -> Result<std::path::PathBuf> {
    let dir = accounts::file_path()?
        .parent()
        .context("accounts.toml has no parent")?
        .parent()
        .context("mail dir has no parent")?
        .join("mail-corpus");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

/// Download mail for analysis.
///
/// **Deliberately unclassified.** The point of a corpus is to find out what
/// kinds of mail actually arrive, and running it through the current
/// classifier would project the existing eight tags onto it and confirm them
/// by construction — every message would get a label and we would learn
/// nothing about whether those are the right labels. The taxonomy has to come
/// from looking at the mail, so what is stored is what arrived.
async fn corpus(since: &str, account: Option<&str>) -> Result<()> {
    let since_ts = format!("{since}T00:00:00Z");
    let tools = MailTools::load()?;
    let wanted: Vec<&mecha_mail::unified::Account> = tools
        .accounts()
        .iter()
        .filter(|a| account.is_none_or(|n| a.name == n))
        .collect();
    if wanted.is_empty() {
        bail!("no matching account; `mecha-mail accounts` lists them");
    }

    for entry in wanted {
        let out_path = corpus_dir()?.join(format!("{}.jsonl", entry.name));
        let mut out = std::io::BufWriter::new(std::fs::File::create(&out_path)?);
        eprintln!(
            "{} ({}) → {}",
            entry.name,
            entry.provider,
            out_path.display()
        );

        let mut written = 0usize;
        match entry.provider {
            Provider::Outlook => {
                let token = entry.manager.access_token().await?;
                let provider = microsoft::graph_mail::OutlookProvider::new(token);
                let mut seen = 0usize;
                written = provider
                    .page_since(&since_ts, |batch| {
                        write_corpus_batch(&mut out, &entry.name, batch).map_err(|e| {
                            types::MailError::ParseError(format!("writing the corpus: {e}"))
                        })?;
                        seen += batch.len();
                        eprint!("\r  {seen} messages");
                        Ok(())
                    })
                    .await?;
            }
            Provider::Google => {
                // Gmail's search already paginates, so the corpus walks it a
                // month at a time: bounded memory, honest progress, and no
                // second pagination implementation to keep correct.
                //
                // Two things the first version got wrong, both the same
                // mistake in different costumes — a corpus that is quietly
                // missing mail reads exactly like a corpus of someone who
                // gets less mail:
                //
                // - The cap was 500 a month, which nine months of a real
                //   year exceeded. Every distribution read off it was then
                //   wrong in the same direction, understating precisely the
                //   busy months an analysis is about. The ceiling is now
                //   high enough to be theoretical, and it is *reported*
                //   when reached rather than applied in silence.
                // - A failed month was `unwrap_or_default()`ed into an empty
                //   one. A hole in the record is not evidence of quiet, and
                //   the analysis cannot tell the two apart afterwards, so
                //   the fetch fails instead.
                const PER_MONTH: u32 = 5_000;
                let token = entry.manager.access_token().await?;
                let provider = google::gmail::GmailProvider::new(token);
                let mut truncated: Vec<String> = Vec::new();
                for (from, to) in month_windows(since)? {
                    let q = format!("after:{from} before:{to}");
                    let batch = provider.search(&q, PER_MONTH).await.with_context(|| {
                        format!("fetching {from} → {to} for account {}", entry.name)
                    })?;
                    if batch.len() as u32 >= PER_MONTH {
                        truncated.push(from.clone());
                    }
                    written += batch.len();
                    write_corpus_batch(&mut out, &entry.name, &batch)?;
                    eprint!("\r  {from} → {written} messages");
                }
                if !truncated.is_empty() {
                    eprintln!();
                    eprintln!(
                        "  warning: {} month(s) hit the {PER_MONTH}-message cap and are \
                         incomplete — treat counts for these as lower bounds: {}",
                        truncated.len(),
                        truncated.join(", ")
                    );
                }
            }
        }
        use std::io::Write as _;
        out.flush()?;
        eprintln!("\r  {written} messages written        ");
    }
    Ok(())
}

/// One JSON object per message. `list_unsubscribe` rides along because it is
/// the deterministic bulk-mail signal, and any analysis wants to separate
/// "mail a person sent me" from "mail a system sent everyone" before counting
/// anything.
fn write_corpus_batch(
    out: &mut impl std::io::Write,
    account: &str,
    batch: &[types::Email],
) -> Result<()> {
    for e in batch {
        let row = serde_json::json!({
            "account": account,
            "thread_id": e.thread_id,
            "message_id": e.id,
            "date": e.date_received,
            "from": e.from_address,
            "from_name": e.from_name,
            "to": e.to_addresses,
            "cc": e.cc_addresses,
            "subject": e.subject,
            "snippet": e.snippet,
            "is_read": e.is_read,
            "has_attachments": e.has_attachments,
            "bulk": e.list_unsubscribe.is_some(),
        });
        writeln!(out, "{row}")?;
    }
    Ok(())
}

/// `YYYY/MM/DD` window pairs from `since` to today, one per month — Gmail's
/// `after:`/`before:` take that format.
fn month_windows(since: &str) -> Result<Vec<(String, String)>> {
    use chrono::Datelike as _;
    let start = chrono::NaiveDate::parse_from_str(since, "%Y-%m-%d")
        .context("--since must be YYYY-MM-DD")?;
    let today = chrono::Utc::now().date_naive();
    let mut out = Vec::new();
    let mut cur = start;
    while cur < today {
        let next = if cur.month() == 12 {
            chrono::NaiveDate::from_ymd_opt(cur.year() + 1, 1, 1)
        } else {
            chrono::NaiveDate::from_ymd_opt(cur.year(), cur.month() + 1, 1)
        }
        .context("date overflow")?;
        let end = next.min(today + chrono::Duration::days(1));
        out.push((
            cur.format("%Y/%m/%d").to_string(),
            end.format("%Y/%m/%d").to_string(),
        ));
        cur = next;
    }
    Ok(out)
}

/// A Google Desktop client's downloaded JSON as a client configuration.
fn google_client_file(path: &std::path::Path) -> Result<ClientConfig> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let (client_id, client_secret) = mecha_mail::wizard::read_google_client_json(&text)
        .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    Ok(ClientConfig {
        client_id,
        client_secret,
        tenant: None,
    })
}

/// Walk a person through registering their own sign-in app, one console page
/// at a time, and come back with its client configuration: Google's from the
/// JSON the last step downloads, Outlook's from the two ids pasted. An app
/// already registered skips the pages: Google's client file by path, or
/// Outlook's ids straight away. `open` opens a page (the browser, or nothing
/// in a test); a client file counts as downloaded when it was written at or
/// after `started`.
fn register_own_app(
    read: &mut impl std::io::BufRead,
    provider: Provider,
    downloads: Option<&std::path::Path>,
    started: std::time::SystemTime,
    open: &dyn Fn(&str),
) -> Result<ClientConfig> {
    use mecha_mail::wizard;
    use std::io::Write;
    let mut line = |prompt: &str| -> Result<String> {
        eprint!("{prompt}");
        std::io::stderr().flush()?;
        let mut s = String::new();
        // End of input, or `q`, stops: nothing is signed in.
        if read.read_line(&mut s)? == 0 || s.trim().eq_ignore_ascii_case("q") {
            eprintln!();
            bail!("stopped — nothing was signed in; `mecha-mail auth` starts again");
        }
        Ok(s.trim().to_string())
    };
    let (intro, steps) = match provider {
        Provider::Google => (
            "mecha does not ship a Gmail sign-in app: you register your own, once, and it \
             signs in every Google account you add. About five minutes; each page opens in \
             your browser.",
            wizard::GOOGLE,
        ),
        Provider::Outlook => (
            "mecha does not ship an Outlook sign-in app: you register your own in Microsoft \
             Entra, once. A work or school account may need an administrator's approval.",
            wizard::MICROSOFT,
        ),
    };
    // A client file from the last day is offered before the walk: a sign-in
    // that timed out after the wizard (Google waits two minutes, and its
    // "unverified app" screen is a pause) must not cost the five pages again,
    // nor hide the file it just downloaded (review of #663).
    // A file refused here, by the owner or the parser, is not offered again
    // by the reuse prompt's search, which reaches back further (review of
    // #709).
    let mut declined: Option<std::path::PathBuf> = None;
    if provider == Provider::Google {
        let recent = started.checked_sub(std::time::Duration::from_secs(24 * 3600));
        if let Some(path) =
            recent.and_then(|since| downloads.and_then(|d| wizard::find_client_json(d, since)))
        {
            eprintln!("\nFound a client file from earlier: {}", path.display());
            if line("Use it? [Y/n] ")?
                .to_ascii_lowercase()
                .starts_with('n')
            {
                eprintln!("Registering a new one, then.");
                declined = Some(path);
            } else {
                match google_client_file(&path) {
                    Ok(client) => return Ok(client),
                    Err(e) => {
                        eprintln!("{e:#} — registering a new one, then.");
                        declined = Some(path);
                    }
                }
            }
        }
    }
    // An app already registered — the one another machine signs in with —
    // skips the walk: it is the same app, and a second registration is five
    // pages for nothing.
    let have = match provider {
        Provider::Google => {
            "\nAlready have a Google sign-in app (a Desktop app client), from another machine \
             say? [y/N] "
        }
        Provider::Outlook => {
            "\nAlready have an Outlook sign-in app (an Entra app registration), from another \
             machine say? [y/N] "
        }
    };
    // Said before the question, so a first-time owner knows what an app is
    // before being asked whether they have one (review of #709).
    eprintln!("\n{intro}");
    let reuse = line(have)?.to_ascii_lowercase().starts_with('y');
    if !reuse {
        eprintln!();
        let mut last_url = "";
        for (i, step) in steps.iter().enumerate() {
            eprintln!("{}. {}", i + 1, step.what);
            // The same page twice is not opened twice.
            if step.url != last_url {
                eprintln!("   {}", step.url);
                open(step.url);
                last_url = step.url;
            }
            line("   Enter when done (q to stop): ")?;
        }
    }
    let home = dirs::home_dir();
    match provider {
        Provider::Google if reuse => {
            eprintln!(
                "\nIts client file, then. If it is not to hand, open the Desktop client at {} \
                 and download its JSON; where Google shows the secret only once, Add secret \
                 makes a new one to download, and the old one keeps working where it is. If the \
                 app is still in Testing, add this account under Audience, Test users. An app \
                 made for something else also needs, as the steps set it:\n  - {}",
                wizard::GOOGLE_CLIENTS,
                // Without it sign-in succeeds and the first read is a 403.
                wizard::GOOGLE[1].what
            );
            // Downloads is searched from any day, so what it finds is asked
            // about, as the offer before the walk is: an old file from another
            // project fails at Google's sign-in, not here (review of #709).
            loop {
                let answer = line(
                    "Client file's path (drag it here), or Enter to take the newest in \
                     Downloads: ",
                )?;
                let path = if answer.is_empty() {
                    match downloads.and_then(|d| wizard::find_client_json(d, std::time::UNIX_EPOCH))
                    {
                        Some(p) if declined.as_ref() == Some(&p) => {
                            eprintln!("That is the newest there; drag the one you mean here");
                            continue;
                        }
                        Some(p) => {
                            eprintln!("Found {}", p.display());
                            if line("Use it? [Y/n] ")?
                                .to_ascii_lowercase()
                                .starts_with('n')
                            {
                                declined = Some(p);
                                continue;
                            }
                            p
                        }
                        None => {
                            eprintln!("No client_secret_*.json in Downloads");
                            continue;
                        }
                    }
                } else {
                    wizard::pasted_path(&answer, home.as_deref())
                };
                match google_client_file(&path) {
                    Ok(client) => return Ok(client),
                    // A file the parser refuses (a Web client, likeliest) is
                    // not offered again either.
                    Err(e) => {
                        eprintln!("{e:#}");
                        declined = Some(path);
                    }
                }
            }
        }
        Provider::Google => {
            // A file found and refused (a Web client, the likeliest mistake)
            // is said and waited past, never the end of the walk (review of
            // #663): the five pages are not walked again for one download.
            let mut refused: Option<std::path::PathBuf> = None;
            loop {
                let found = downloads.and_then(|d| wizard::find_client_json(d, started));
                if let Some(path) = found.filter(|p| refused.as_ref() != Some(p)) {
                    eprintln!("Found {}", path.display());
                    match google_client_file(&path) {
                        Ok(client) => {
                            eprintln!(
                                "(once you are signed in, mecha keeps what it needs with the \
                                 account; that file can then be deleted.)"
                            );
                            return Ok(client);
                        }
                        Err(e) => {
                            eprintln!("{e:#}");
                            refused = Some(path);
                        }
                    }
                }
                let prompt = if refused.is_some() {
                    "Download a Desktop app client's file and press Enter, or paste its path: "
                } else {
                    "No downloaded client file yet. Enter once it has downloaded, or paste its \
                     path: "
                };
                let answer = line(prompt)?;
                if !answer.is_empty() {
                    match google_client_file(&wizard::pasted_path(&answer, home.as_deref())) {
                        Ok(client) => return Ok(client),
                        Err(e) => eprintln!("{e:#}"),
                    }
                }
            }
        }
        Provider::Outlook => {
            if reuse {
                // The two app-level settings a registration made for something
                // else may lack, in the walk's own words: without them the
                // device code fails at Entra, after the wizard (review of #709).
                eprintln!(
                    "\nBoth ids are on the app registration's Overview page. An app registered \
                     for something else needs these two, as the steps set them:"
                );
                for step in &wizard::MICROSOFT[1..3] {
                    eprintln!("  - {}", step.what);
                }
            }
            let client_id = loop {
                let a = line("Application (client) ID: ")?;
                match wizard::entra_id(&a, false) {
                    Some(id) => break id,
                    None => eprintln!("that is not an id like 1a2b3c4d-…; copy it from Overview"),
                }
            };
            let tenant = loop {
                let a = line(
                    "Directory (tenant) ID, or Enter for `common` (any organisation and \
                     personal accounts): ",
                )?;
                let a = if a.is_empty() {
                    "common".to_string()
                } else {
                    a
                };
                match wizard::entra_id(&a, true) {
                    Some(t) => break t,
                    None => eprintln!("that is not an id like 1a2b3c4d-…, or `common`"),
                }
            };
            Ok(ClientConfig {
                client_id,
                client_secret: String::new(),
                tenant: Some(tenant),
            })
        }
    }
}

/// Ask, at a terminal, whichever of the provider and the name was not given.
/// The default name is one a person would choose and the file does not
/// already hold for another provider.
fn ask_account(
    read: &mut impl std::io::BufRead,
    file: &accounts::AccountsFile,
    name: Option<String>,
    provider: Option<Provider>,
) -> Result<(String, Provider)> {
    use std::io::Write;
    let mut line = |prompt: &str| -> Result<Option<String>> {
        eprint!("{prompt}");
        std::io::stderr().flush()?;
        let mut s = String::new();
        // End of input is not Enter: nothing is signed in on a Ctrl-D.
        if read.read_line(&mut s)? == 0 {
            eprintln!();
            return Ok(None);
        }
        Ok(Some(s.trim().to_string()))
    };
    let provider = match provider {
        Some(p) => p,
        None => {
            eprintln!("Which kind of account?");
            eprintln!("  1. Google — Gmail and Google Calendar");
            eprintln!("  2. Outlook — Microsoft 365, Outlook.com and Hotmail");
            loop {
                match line("Choose [1]: ")?.as_deref() {
                    None => bail!("nothing was signed in"),
                    Some("" | "1" | "g" | "google") => break Provider::Google,
                    Some("2" | "o" | "outlook") => break Provider::Outlook,
                    Some(_) => eprintln!("1 or 2"),
                }
            }
        }
    };
    let name = match name {
        Some(n) => n,
        None => {
            let free = |n: &&str| {
                file.accounts
                    .iter()
                    .all(|a| a.name != *n || a.provider == provider)
            };
            let first = match provider {
                Provider::Google => ["personal", "gmail"],
                Provider::Outlook => ["work", "outlook"],
            };
            // A default is a name nothing holds yet: defaulting to an existing
            // account would sign that one in again, not add a new one.
            let default = first
                .into_iter()
                .find(|n| file.accounts.iter().all(|a| a.name != *n))
                .unwrap_or("");
            eprintln!(
                "Name it — the word you will use for it, like `personal` or `work` (lowercase \
                 letters, digits, - and _)."
            );
            loop {
                let prompt = if default.is_empty() {
                    "Name: ".to_string()
                } else {
                    format!("Name [{default}]: ")
                };
                let Some(answer) = line(&prompt)? else {
                    bail!("nothing was signed in")
                };
                let answer = if answer.is_empty() {
                    default.to_string()
                } else {
                    answer.to_lowercase()
                };
                if accounts::valid_name(&answer) && free(&answer.as_str()) {
                    break answer;
                }
                eprintln!("that name is taken by another provider, or has a character it cannot");
            }
        }
    };
    Ok((name, provider))
}

/// Load the registry, or start an empty one — `auth` and `import` are how
/// the file comes to exist.
fn load_or_empty() -> Result<accounts::AccountsFile> {
    match accounts::file_path()?.exists() {
        true => accounts::load(),
        false => Ok(accounts::AccountsFile::default()),
    }
}

/// Register `name` as `provider`, refusing to silently repurpose a name that
/// already means a different provider's mailbox.
fn register(file: &mut accounts::AccountsFile, name: &str, provider: Provider) -> Result<()> {
    if !accounts::valid_name(name) {
        bail!("account name `{name}` is invalid: lowercase letters, digits, `-` and `_` only");
    }
    match file.accounts.iter().find(|a| a.name == name) {
        Some(existing) if existing.provider != provider => bail!(
            "account `{name}` already exists as {} — pick another name or remove it first",
            existing.provider
        ),
        Some(_) => {}
        // `grant_lifetime_days` is left unset on purpose: whether this
        // provider expires the grant on a schedule depends on the OAuth
        // client's publishing status, which no API reports. The user
        // declares it if they know it.
        None => file.accounts.push(AccountEntry {
            name: name.to_string(),
            provider,
            grant_lifetime_days: None,
        }),
    }
    Ok(())
}

/// One coherent client registration. Resolved as a **unit** from a single
/// source — flags/env, this account's store, or one sibling account — never
/// assembled field-by-field across sources, because a client id paired with
/// a different registration's secret (or a Google id fed to Entra) fails
/// only after the user completes the whole browser flow.
struct ClientConfig {
    client_id: String,
    client_secret: String,
    tenant: Option<String>,
}

/// A stored login is usable as a client-config source for `provider` only
/// when it plausibly belongs to it: Entra logins record a tenant, Google
/// ones never do. Guards against a leftover oauth.json from a removed
/// account of the other provider being consumed silently.
fn consistent_with(creds: &token::StoredCredentials, provider: Provider) -> bool {
    match provider {
        Provider::Google => creds.tenant.is_none(),
        Provider::Outlook => creds.tenant.is_some(),
    }
}

fn resolve_client(
    provider: Provider,
    name: &str,
    file: &accounts::AccountsFile,
    client_id: Option<String>,
    client_secret: Option<String>,
    tenant: Option<String>,
) -> Result<Option<ClientConfig>> {
    // The legacy binaries' env names, per provider on purpose: one shared
    // variable would feed a Google client id to the Entra flow.
    let env = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());
    let (id_env, secret_env, tenant_env) = match provider {
        Provider::Google => ("GMAIL_CLIENT_ID", Some("GMAIL_CLIENT_SECRET"), None),
        Provider::Outlook => ("OUTLOOK_CLIENT_ID", None, Some("OUTLOOK_TENANT_ID")),
    };

    let explicit_id = client_id.or_else(|| env(id_env));
    let explicit_secret = client_secret
        .or_else(|| secret_env.and_then(env))
        .unwrap_or_default();
    let explicit_tenant = tenant.or_else(|| tenant_env.and_then(env));

    if let Some(client_id) = explicit_id {
        let tenant = match provider {
            Provider::Outlook => Some(explicit_tenant.with_context(|| {
                format!("no tenant: pass --tenant or set {}", tenant_env.unwrap())
            })?),
            Provider::Google => None,
        };
        return Ok(Some(ClientConfig {
            client_id,
            client_secret: explicit_secret,
            tenant,
        }));
    }

    // No explicit id: take the whole registration from one stored login —
    // this account's own (re-auth needs no flags), else the first
    // provider-consistent sibling.
    let stored = accounts::credentials_path(name)
        .ok()
        .and_then(|p| token::load(&p).ok())
        .filter(|c| consistent_with(c, provider));
    let sibling = || {
        file.accounts
            .iter()
            .filter(|a| a.provider == provider && a.name != name)
            .find_map(|a| {
                accounts::credentials_path(&a.name)
                    .ok()
                    .and_then(|p| token::load(&p).ok())
                    .filter(|c| consistent_with(c, provider))
            })
    };
    // Nothing named and nothing stored: `None`, and the caller walks a
    // person through registering their own app. Mail ships no client of
    // mecha's (`mecha_mail::builtin`'s doc says why).
    Ok(stored.or_else(sibling).map(|source| ClientConfig {
        client_id: source.client_id,
        client_secret: source.client_secret,
        tenant: source.tenant,
    }))
}

/// The sign-in app a person named on the command line, if any.
struct OwnClient {
    id: Option<String>,
    secret: Option<String>,
    tenant: Option<String>,
    json: Option<std::path::PathBuf>,
}

async fn auth(
    name: Option<String>,
    provider: Option<Provider>,
    own: OwnClient,
    port: u16,
    paste: bool,
) -> Result<()> {
    let mut file = load_or_empty()?;
    // `mecha-mail auth` alone asks which kind and what to call it — what
    // `mecha setup` runs, so a yes there leads to a sign-in page rather than
    // to a command line to complete (the owner, 2026-10-12).
    let (name, provider) = match (name, provider) {
        (Some(n), Some(p)) => (n, p),
        (name, provider) => {
            use std::io::IsTerminal;
            if !std::io::stdin().is_terminal() {
                bail!(
                    "name the account and its provider: `mecha-mail auth <name> --provider \
                     google|outlook`"
                );
            }
            ask_account(&mut std::io::stdin().lock(), &file, name, provider)?
        }
    };
    // Said rather than silently ignored: a person who passed `--paste` is
    // telling us they have no browser here, and letting that pass unmentioned
    // on a flow that never needed one invites them to think it did something.
    if paste && provider == Provider::Outlook {
        eprintln!(
            "note: --paste is a Google flag. Outlook signs in with a device code, \
             which already needs no browser on this machine."
        );
    }
    register(&mut file, &name, provider)?;
    let path = accounts::credentials_path(&name)?;
    let client = match own.json {
        Some(path) => {
            anyhow::ensure!(
                provider == Provider::Google,
                "--client-json is a Google client file; Outlook takes --client-id and --tenant"
            );
            google_client_file(&path)?
        }
        None => match resolve_client(provider, &name, &file, own.id, own.secret, own.tenant)? {
            Some(client) => client,
            // Nothing named and nothing stored: a person registers their own
            // app, walked through it, rather than being handed a flag to go
            // and find (the owner, 2026-10-12).
            None => {
                use std::io::IsTerminal;
                if !std::io::stdin().is_terminal() {
                    bail!(
                        "no sign-in app for {provider} yet: run `mecha-mail auth` at a terminal \
                         to register one (a few minutes, once), or pass --client-id{}",
                        match provider {
                            Provider::Google => " and --client-secret, or --client-json",
                            Provider::Outlook => " and --tenant",
                        }
                    );
                }
                let downloads = mecha_mail::wizard::downloads_dir();
                register_own_app(
                    &mut std::io::stdin().lock(),
                    provider,
                    downloads.as_deref(),
                    std::time::SystemTime::now(),
                    &|url| {
                        mecha_mail::builtin::open_browser(url);
                    },
                )?
            }
        },
    };

    let creds = match provider {
        Provider::Google => {
            let capture = if paste {
                google::auth::Capture::Paste
            } else {
                google::auth::Capture::Listen
            };
            google::auth::interactive_flow(client.client_id, client.client_secret, port, capture)
                .await?
        }
        Provider::Outlook => {
            // resolve_client guarantees a tenant for Outlook.
            microsoft::auth::device_flow(client.client_id, client.tenant.unwrap()).await?
        }
    };

    let address = creds.account.clone();
    token::save(&path, &creds)?;
    accounts::save(&file)?;
    eprintln!(
        "\n✓ account `{name}` ({provider}) authenticated{}\n  credentials in {}",
        address.map(|a| format!(" as {a}")).unwrap_or_default(),
        path.display()
    );
    Ok(())
}

fn import(name: String, provider: Provider) -> Result<()> {
    let legacy = match provider {
        Provider::Google => token::provider_path("google", "MECHA_GOOGLE_DIR")?,
        Provider::Outlook => token::provider_path("outlook", "MECHA_OUTLOOK_DIR")?,
    };
    // Parse rather than copy bytes: a torn or foreign file should fail here,
    // not at first serve.
    let creds = token::load(&legacy)
        .with_context(|| format!("no importable {provider} login at {}", legacy.display()))?;

    let mut file = load_or_empty()?;
    register(&mut file, &name, provider)?;
    // Never overwrite a live login: `auth` re-authing in place is expected;
    // a byte-copy silently swapping which mailbox answers to `name` — and
    // destroying its working refresh token — is not.
    let existing = accounts::credentials_path(&name)?;
    if existing.exists() {
        bail!(
            "account `{name}` already has credentials at {} — pick another name, \
             or remove that file first if you mean to replace the login",
            existing.display()
        );
    }
    token::save(&accounts::credentials_path(&name)?, &creds)?;
    accounts::save(&file)?;
    eprintln!(
        "✓ imported {} as account `{name}`{}",
        legacy.display(),
        creds.account.map(|a| format!(" ({a})")).unwrap_or_default()
    );
    Ok(())
}

fn list_accounts() -> Result<()> {
    let file = accounts::load()?;
    for entry in &file.accounts {
        let path = accounts::credentials_path(&entry.name).ok();
        let address = path
            .as_deref()
            .and_then(|p| token::load(p).ok())
            .and_then(|c| c.account)
            .unwrap_or_else(|| "(no stored address)".into());
        let default = if file.default.as_deref() == Some(entry.name.as_str()) {
            "  [default]"
        } else {
            ""
        };
        println!(
            "{:<12} {:<8} {address}{default}",
            entry.name,
            entry.provider.to_string()
        );
        // A dead login is the first thing this listing exists to reveal:
        // the marker is written by the refresh path the moment a provider
        // says the token is revoked, and cleared by the next successful
        // refresh or re-auth — so this line costs no network call.
        if let Some(marker) = path.as_deref().and_then(token::load_auth_error) {
            println!(
                "             !! DEAD since {}: {}",
                marker.at, marker.message
            );
        }
    }
    if file.default.is_none() {
        println!(
            "\nno default set — new mail/events need an explicit account \
             (set one: mecha-mail default <name>)"
        );
    }
    Ok(())
}

fn set_default(name: Option<String>, mail: bool, calendar: bool) -> Result<()> {
    let mut file = accounts::load()?;
    match name {
        None => {
            // Reading prints what each create would actually resolve to,
            // not the raw fields: "what is my default" is a question about
            // where the next message and the next event go, and with a
            // fallback in play the stored value and the effective one are
            // not always the same string.
            let line = |label: &str, value: Option<&str>| {
                println!("{label}: {}", value.unwrap_or("(none)"));
            };
            line("default", file.default.as_deref());
            line("mail", file.mail_default());
            line("calendar", file.calendar_default());
            Ok(())
        }
        Some(name) => {
            if !file.accounts.iter().any(|a| a.name == name) {
                bail!(
                    "no account `{name}`; configured: {}",
                    file.accounts
                        .iter()
                        .map(|a| a.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            // Both flags together is the general default by another name,
            // and saying so beats writing two overrides that shadow it.
            let (set_mail, set_calendar) = (mail, calendar);
            match (set_mail, set_calendar) {
                (false, false) | (true, true) => {
                    file.default = Some(name.clone());
                    eprintln!("✓ default account: {name}");
                }
                (true, false) => {
                    file.default_mail = Some(name.clone());
                    eprintln!(
                        "✓ default account for outgoing mail: {name} \
                         (new events still go to `{}`)",
                        file.calendar_default().unwrap_or("(none)")
                    );
                }
                (false, true) => {
                    file.default_calendar = Some(name.clone());
                    eprintln!(
                        "✓ default account for new events: {name} \
                         (mail still goes from `{}`)",
                        file.mail_default().unwrap_or("(none)")
                    );
                }
            }
            accounts::save(&file)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `serve` and this binary are installed apart, and `--skip` is the one
    /// thing the calendar page's read passes between them: the pairs must
    /// parse as pairs, flat and in order, whatever a calendar id looks like.
    #[test]
    fn events_takes_skip_as_pairs_and_an_id_may_look_like_a_flag() {
        use clap::Parser;
        let parse = |extra: &[&str]| {
            let mut args = vec!["mecha-mail", "events", "--from", "a", "--to", "b"];
            args.extend_from_slice(extra);
            Cli::try_parse_from(args)
        };
        let skips = |extra: &[&str]| match parse(extra).unwrap().command {
            Some(Command::Events { skip, .. }) => skip,
            _ => panic!("not the events verb"),
        };
        assert!(skips(&[]).is_empty());
        assert_eq!(
            skips(&["--skip", "work", "c1", "--skip", "home", "c2"]),
            ["work", "c1", "home", "c2"]
        );
        // A provider's id is third-party text: one that starts with a dash,
        // or is another flag's name, is still this flag's value.
        assert_eq!(
            skips(&["--skip", "work", "--from", "--skip", "home", "-x"]),
            ["work", "--from", "home", "-x"]
        );
        // Half a pair is refused, never read as a calendar with no account.
        assert!(parse(&["--skip", "work"]).is_err());
    }

    #[test]
    fn rules_apply_filter_requires_dry_run_at_argument_parsing() {
        use clap::Parser;
        for pass in ["--headers", "--after-classify"] {
            assert!(Cli::try_parse_from([
                "mecha-mail",
                "rules",
                "apply",
                pass,
                "--rule",
                "notice"
            ])
            .is_err());
            assert!(Cli::try_parse_from([
                "mecha-mail",
                "rules",
                "apply",
                pass,
                "--rule",
                "notice",
                "--dry-run"
            ])
            .is_ok());
        }
        assert!(Cli::try_parse_from(["mecha-mail", "rules", "apply", "--rule", "notice"]).is_err());
    }

    #[test]
    fn rule_test_has_no_live_or_timer_window_option() {
        assert!(Cli::try_parse_from([
            "mecha-mail",
            "rules",
            "test",
            "notice",
            "--account",
            "campus"
        ])
        .is_ok());
        for flag in ["--live", "--headers", "--after-classify", "--test-window"] {
            assert!(Cli::try_parse_from(["mecha-mail", "rules", "test", "notice", flag]).is_err());
        }
        assert!(
            Cli::try_parse_from(["mecha-mail", "rules", "apply", "--test-window", "30d"]).is_err()
        );
        assert!(Cli::try_parse_from([
            "mecha-mail",
            "rules",
            "apply",
            "--dry-run",
            "--rule",
            "first",
            "--rule",
            "second"
        ])
        .is_ok());
    }

    #[test]
    fn rules_apply_flags_are_exclusive_and_not_an_mcp_tool() {
        assert!(Cli::try_parse_from([
            "mecha-mail",
            "rules",
            "apply",
            "--headers",
            "--after-classify"
        ])
        .is_err());
        for flag in ["--headers", "--after-classify"] {
            assert!(Cli::try_parse_from([
                "mecha-mail",
                "rules",
                "apply",
                flag,
                "--account",
                "campus",
                "--dry-run"
            ])
            .is_ok());
        }
        assert!(Cli::try_parse_from(["mecha-mail", "rules", "apply"]).is_ok());
        let file = accounts::AccountsFile::default();
        assert!(!mecha_mail::unified::tool_definitions(&[], &file)
            .iter()
            .any(|tool| tool["name"].as_str().is_some_and(|n| n.contains("rules"))));
    }

    /// The 2026-08-14 review finding: the re-verify had been scoped to the
    /// account the event lands on (to stop one dead token from blocking
    /// every booking), which silently dropped cross-account collision
    /// detection — a slot free on `campus` but busy on `personal`
    /// double-booked with no record anywhere. The scope must stay the full
    /// fan-out; the dead-token case is `classify_partial`'s job now.
    #[test]
    fn the_booking_reverify_fans_out_over_every_account() {
        assert_eq!(
            reverify_scope(Some("campus")),
            None,
            "a slot free on the event's account but busy on another must still collide"
        );
        assert_eq!(reverify_scope(None), None);
    }

    fn entry(name: &str, provider: Provider) -> AccountEntry {
        AccountEntry {
            name: name.into(),
            provider,
            grant_lifetime_days: None,
        }
    }

    /// `mecha-mail auth` alone: Enter twice is a Google account called
    /// `personal`, the second kind defaults to `work`, a default never names
    /// an account that exists, and end of input signs nothing in.
    #[test]
    fn a_bare_auth_asks_the_kind_and_a_name() {
        let empty = accounts::AccountsFile::default();
        let ask = |input: &str, file: &accounts::AccountsFile| {
            ask_account(
                &mut std::io::Cursor::new(input.to_string()),
                file,
                None,
                None,
            )
        };
        assert_eq!(
            ask("\n\n", &empty).unwrap(),
            ("personal".into(), Provider::Google)
        );
        assert_eq!(
            ask("2\n\n", &empty).unwrap(),
            ("work".into(), Provider::Outlook)
        );
        let mut file = accounts::AccountsFile::default();
        file.accounts.push(entry("personal", Provider::Google));
        assert_eq!(
            ask("1\n\n", &file).unwrap(),
            ("gmail".into(), Provider::Google)
        );
        // A name another provider holds is refused, and asked again.
        assert_eq!(
            ask("2\npersonal\nCampus\n", &file).unwrap(),
            ("campus".into(), Provider::Outlook)
        );
        assert!(ask("", &empty).is_err());
        assert!(ask("1\n", &empty).is_err());
        // Whatever was given on the command line is not asked.
        assert_eq!(
            ask_account(
                &mut std::io::Cursor::new(String::new()),
                &empty,
                Some("home".into()),
                Some(Provider::Google)
            )
            .unwrap(),
            ("home".into(), Provider::Google)
        );
    }

    /// With nothing named and nothing stored there is no client — mail ships
    /// none — and the wizard runs; an explicit id still wins.
    #[test]
    fn a_first_account_has_no_client_until_one_is_registered() {
        if ["GMAIL_CLIENT_ID", "OUTLOOK_CLIENT_ID"]
            .iter()
            .any(|v| std::env::var_os(v).is_some())
        {
            return;
        }
        let empty = accounts::AccountsFile::default();
        let name = "nobody-signed-in-as-this";
        for provider in [Provider::Google, Provider::Outlook] {
            assert!(resolve_client(provider, name, &empty, None, None, None)
                .unwrap()
                .is_none());
        }
        let own = resolve_client(
            Provider::Google,
            name,
            &empty,
            Some("mine.apps.googleusercontent.com".into()),
            None,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(own.client_id, "mine.apps.googleusercontent.com");
    }

    /// Google: every page is opened in order, and the client comes from the
    /// file the last step downloaded — or from a path pasted when the
    /// download is somewhere else.
    #[test]
    fn the_google_wizard_ends_at_the_downloaded_client() {
        let dir = std::env::temp_dir().join(format!("mecha-wiz-g-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let opened = std::cell::RefCell::new(Vec::new());
        let open = |u: &str| opened.borrow_mut().push(u.to_string());
        let steps = mecha_mail::wizard::GOOGLE.len();
        // Nothing in Downloads: Enter once (still nothing), then a path.
        let file = dir.join("elsewhere.json");
        std::fs::write(
            &file,
            r#"{"installed":{"client_id":"9-z.apps.googleusercontent.com","client_secret":"s"}}"#,
        )
        .unwrap();
        let input = format!("\n{}\n{}\n", "\n".repeat(steps), file.display());
        let empty_downloads = dir.join("dl");
        std::fs::create_dir_all(&empty_downloads).unwrap();
        let got = register_own_app(
            &mut std::io::Cursor::new(input),
            Provider::Google,
            Some(&empty_downloads),
            std::time::SystemTime::now(),
            &open,
        );
        let _ = std::fs::remove_dir_all(&dir);
        let got = got.unwrap();
        assert_eq!(got.client_id, "9-z.apps.googleusercontent.com");
        assert_eq!(got.tenant, None);
        // Every page, once each, in the order the steps give.
        assert_eq!(
            *opened.borrow(),
            mecha_mail::wizard::GOOGLE
                .iter()
                .map(|s| s.url.to_string())
                .collect::<Vec<_>>()
        );
        // `q` stops, and so does end of input.
        let stop = |input: &str| {
            register_own_app(
                &mut std::io::Cursor::new(input.to_string()),
                Provider::Google,
                None,
                std::time::SystemTime::now(),
                &|_| {},
            )
            .is_err()
        };
        assert!(stop("q\n"));
        assert!(stop("\n"));
    }

    /// A Web client's file in Downloads — the likeliest mistake — is said
    /// and waited past, not the end of the walk; a good file pasted after it
    /// is taken (review of #663).
    #[test]
    fn a_refused_download_is_waited_past() {
        let dir = std::env::temp_dir().join(format!("mecha-wiz-r-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("client_secret_web.json"),
            r#"{"web":{"client_id":"1-w.apps.googleusercontent.com"}}"#,
        )
        .unwrap();
        let good = dir.join("good.json");
        std::fs::write(
            &good,
            r#"{"installed":{"client_id":"2-d.apps.googleusercontent.com","client_secret":"s"}}"#,
        )
        .unwrap();
        let steps = mecha_mail::wizard::GOOGLE.len();
        // Enter once past the refusal (the same file is not tried again),
        // then the good file's path.
        let input = format!("\n{}\n{}\n", "\n".repeat(steps), good.display());
        let got = register_own_app(
            &mut std::io::Cursor::new(input),
            Provider::Google,
            Some(&dir),
            std::time::UNIX_EPOCH,
            &|_| {},
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.unwrap().client_id, "2-d.apps.googleusercontent.com");
    }

    /// A client file downloaded earlier — a sign-in that timed out after the
    /// wizard — is offered before the five pages, and taken on Enter
    /// (review of #663).
    #[test]
    fn a_client_file_from_earlier_is_offered_first() {
        let dir = std::env::temp_dir().join(format!("mecha-wiz-e-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("client_secret_earlier.json"),
            r#"{"installed":{"client_id":"3-e.apps.googleusercontent.com","client_secret":"s"}}"#,
        )
        .unwrap();
        let opened = std::cell::Cell::new(0);
        let got = register_own_app(
            &mut std::io::Cursor::new(b"\n".to_vec()),
            Provider::Google,
            Some(&dir),
            std::time::SystemTime::now(),
            &|_| opened.set(opened.get() + 1),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.unwrap().client_id, "3-e.apps.googleusercontent.com");
        assert_eq!(opened.get(), 0, "no page walked again");
    }

    /// Outlook: two ids pasted, a malformed one asked again, and Enter for
    /// the directory is `common`.
    #[test]
    fn the_outlook_wizard_takes_two_ids() {
        let steps = mecha_mail::wizard::MICROSOFT.len();
        let id = "12345678-0000-4000-8000-0123456789ab";
        let input = format!("\n{}not-an-id\n{id}\n\n", "\n".repeat(steps));
        let got = register_own_app(
            &mut std::io::Cursor::new(input),
            Provider::Outlook,
            None,
            std::time::SystemTime::now(),
            &|_| {},
        )
        .unwrap();
        assert_eq!(got.client_id, id);
        assert_eq!(got.tenant.as_deref(), Some("common"));
        // The four Entra steps share one page, which is opened once.
        let opened = std::cell::Cell::new(0);
        let input = format!("\n{}{id}\n\n", "\n".repeat(steps));
        register_own_app(
            &mut std::io::Cursor::new(input),
            Provider::Outlook,
            None,
            std::time::SystemTime::now(),
            &|_| opened.set(opened.get() + 1),
        )
        .unwrap();
        assert_eq!(opened.get(), 1);
        assert!(got.client_secret.is_empty());
    }

    /// An app already registered skips every page: Google's client file by
    /// a pasted path (quoted, as a drag-and-drop gives it, after a wrong one
    /// is said and asked again) or by Enter from Downloads, however old,
    /// once confirmed; Outlook's two ids straight away.
    #[test]
    fn a_sign_in_app_you_already_have_skips_the_walk() {
        let dir = std::env::temp_dir().join(format!("mecha-wiz-h-{}", std::process::id()));
        let downloads = dir.join("dl");
        std::fs::create_dir_all(&downloads).unwrap();
        let file = dir.join("my client.json");
        std::fs::write(
            &file,
            r#"{"installed":{"client_id":"4-h.apps.googleusercontent.com","client_secret":"s"}}"#,
        )
        .unwrap();
        let opened = std::cell::Cell::new(0);
        let open = |_: &str| opened.set(opened.get() + 1);
        let run = |input: String, provider| {
            register_own_app(
                &mut std::io::Cursor::new(input),
                provider,
                Some(&downloads),
                std::time::SystemTime::now(),
                &open,
            )
        };
        // A path that is not there is said and asked again; then the file,
        // quoted. Enter with nothing in Downloads is asked again too.
        let pasted = format!(
            "y\n{}\n\n'{}'\n",
            dir.join("missing.json").display(),
            file.display()
        );
        assert_eq!(
            run(pasted, Provider::Google).unwrap().client_id,
            "4-h.apps.googleusercontent.com"
        );
        // Enter offers the newest client file in Downloads, from any day,
        // and Enter again takes it.
        std::fs::write(
            downloads.join("client_secret_5-d.apps.googleusercontent.com.json"),
            r#"{"installed":{"client_id":"5-d.apps.googleusercontent.com","client_secret":"s"}}"#,
        )
        .unwrap();
        // Declined, the same file is not offered again; Enter on the second
        // ask is still that one refused, so the path is pasted.
        let declined = register_own_app(
            &mut std::io::Cursor::new(format!("y\n\nn\n\n{}\n", file.display())),
            Provider::Google,
            Some(&downloads),
            std::time::SystemTime::now() + std::time::Duration::from_secs(25 * 3600),
            &open,
        );
        // A Web client's file in Downloads, taken and refused, is not
        // offered again: the next Enter says so, and a path is pasted.
        let web = dir.join("web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(
            web.join("client_secret_web.json"),
            r#"{"web":{"client_id":"6-w.apps.googleusercontent.com"}}"#,
        )
        .unwrap();
        let refused = register_own_app(
            &mut std::io::Cursor::new(format!("y\n\n\n\n{}\n", file.display())),
            Provider::Google,
            Some(&web),
            std::time::SystemTime::now() + std::time::Duration::from_secs(25 * 3600),
            &open,
        );
        // Declined at the offer before the walk, the same file is not
        // offered again by the reuse prompt (its Enter says so).
        let early = register_own_app(
            &mut std::io::Cursor::new(format!("n\ny\n\n{}\n", file.display())),
            Provider::Google,
            Some(&downloads),
            std::time::SystemTime::now(),
            &open,
        );
        let from_downloads = register_own_app(
            &mut std::io::Cursor::new(b"y\n\n\n".to_vec()),
            Provider::Google,
            Some(&downloads),
            // Started after the file was written: the recent-file offer
            // does not see it, so the answer is the question's.
            std::time::SystemTime::now() + std::time::Duration::from_secs(25 * 3600),
            &open,
        );
        let id = "12345678-0000-4000-8000-0123456789ab";
        let outlook = run(format!("y\n{id}\n\n"), Provider::Outlook);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            from_downloads.unwrap().client_id,
            "5-d.apps.googleusercontent.com"
        );
        assert_eq!(
            declined.unwrap().client_id,
            "4-h.apps.googleusercontent.com"
        );
        assert_eq!(refused.unwrap().client_id, "4-h.apps.googleusercontent.com");
        assert_eq!(early.unwrap().client_id, "4-h.apps.googleusercontent.com");
        let outlook = outlook.unwrap();
        assert_eq!(outlook.client_id, id);
        assert_eq!(outlook.tenant.as_deref(), Some("common"));
        assert_eq!(opened.get(), 0, "no page walked");
    }
}
