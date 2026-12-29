//! What the owner reads before saying yes, at the terminal and on the
//! vault's page alike: one source, so an approval means the same at both.

use crate::definition::{Charged, Definition};
use crate::enrolled::Site;
use crate::entry::{Carried, Kind};
use crate::store::{Listed, Standing};

/// An entry as the owner reads it before approving: every field that
/// decides where the secret can go, and no value.
pub fn describe(listed: &Listed) -> String {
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
    if let Some(carried) = &entry.carried {
        row(
            "sent as",
            match carried {
                Carried::Traded(path) => format!(
                    "a client secret, only to POST {path}; the short pass it is traded for goes \
                     in the header {}: {}…",
                    carried.header(),
                    carried.prefix()
                ),
                _ => format!("the header {}: {}…", carried.header(), carried.prefix()),
            },
        );
    }
    if entry.handle.kind() == Kind::SigningKey {
        row(
            "sent as",
            "nothing: it signs a request, and is not in it".into(),
        );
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

/// A vendor's definition as the owner reads it: what is fetched, how an
/// invoice is found in the answer, and which charges it answers.
pub fn describe_definition(definition: &Definition) -> String {
    let mut out = String::new();
    let mut row = |label: &str, value: String| out.push_str(&format!("  {label:<12}{value}\n"));
    // Quoted like an account name: text from a file, shown where the
    // owner is deciding.
    // The requests themselves are the entry's, listed with it; what is
    // said here is what the definition adds to them.
    if !definition.lookups.is_empty() {
        row(
            "looks up",
            format!(
                "in {:?}, whatever a program of yours asks for among: {}",
                definition.name,
                definition.lookups.join(", ")
            ),
        );
    }
    if let Some(client_id) = &definition.client_id {
        row("signs in as", format!("{client_id:?}"));
    }
    for (name, value) in &definition.headers {
        row("also sends", format!("the header {name}: {value:?}"));
    }
    if !definition.has_invoices() {
        return out;
    }
    row(
        "fetches",
        format!("invoices from {:?}, by its definition", definition.name),
    );
    let names: Vec<String> = definition
        .descriptors
        .iter()
        .map(|d| format!("{d:?}"))
        .collect();
    row("on a card", names.join(", "));
    row(
        "charged",
        match definition.charged {
            Some(Charged::SameMonth) => "in the month an invoice is for".into(),
            Some(Charged::NextMonth) => "in the month after the one an invoice is for".into(),
            None => "not stated".into(),
        },
    );
    if let Some(aws) = &definition.aws {
        row("account", format!("{:?}", aws.account));
        row(
            "signs",
            format!(
                "as the access key {:?}, two requests and no other: {} and {}",
                aws.access_key_id,
                crate::aws::LIST,
                crate::aws::FILE
            ),
        );
    }
    let Some(invoices) = definition.invoices() else {
        return out;
    };
    let list = invoices.list;
    row(
        "lists with",
        match &list.pages {
            None => format!("GET {}", invoices.list_target(1)),
            Some(pages) => format!("GET {}, up to page {}", invoices.list_target(1), pages.max),
        },
    );
    let mut places = format!("id {:?}, month {:?}", list.id, list.period);
    if let Some(amount) = &list.amount {
        places.push_str(&format!(", amount {amount:?}"));
    }
    row(
        "reads",
        format!("each invoice in {:?}: {places}", list.items),
    );
    row("file from", format!("GET {}", invoices.file.path));
    out
}

/// Seconds since the epoch as `2026-12-13 14:05 UTC`.
pub fn date(secs: u64) -> String {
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

/// A site as the owner reads it before enrolling it, and after.
pub fn describe_site(site: &Site) -> String {
    let mut out = format!("{}\n", site.name);
    let mut row = |label: &str, value: String| out.push_str(&format!("  {label:<12}{value}\n"));
    row("starts at", format!("{}{}", site.start, site.path));
    for host in &site.hosts {
        row("may open", host.to_string());
    }
    if !site.assets.is_empty() {
        row("may fetch", "from these, and never open one:".into());
    }
    for host in &site.assets {
        row("", host.to_string());
    }
    for kind in &site.allowed {
        row("allows", kind.words());
    }
    match &site.login {
        Some(login) => row("signs in", format!("as {login:?} without a password")),
        None => row("signs in", format!("with {}/password", site.name)),
    }
    if let Some(mail) = &site.emailed {
        use crate::enrolled::Wants;
        row("mail from", mail.from.clone());
        match &mail.wants {
            Wants::Code { length, digits } => {
                let kind = if *digits {
                    "digits"
                } else {
                    "letters and digits, at least one a digit"
                };
                row("code", format!("{length} {kind}"));
            }
            Wants::Link { host, path } => row("link", format!("at or under https://{host}{path}")),
        }
    }
    row(
        "as",
        format!("{:?}, and stops if it shows another", site.account),
    );
    out
}
