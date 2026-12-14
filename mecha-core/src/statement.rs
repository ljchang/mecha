//! A card statement's rows read against the vendors the owner approved:
//! which of them have a charge in a month (`docs/VAULT-DESIGN.md` §7).
//!
//! **No model is anywhere in this.** The rows are a table's cells
//! (`mecha-mail tables`), the vendors and the text a statement shows for
//! each come from the vault (`mecha/vault/vendors`), and the match is a
//! cell holding that text. What comes out is the month's need list as
//! the owner will be shown it before it is sent anywhere.
//!
//! **A reading keeps counts and never a row.** A statement is every
//! charge on the owner's card. What is kept of it here is how many rows
//! matched each vendor, and nothing of what the others said.
//!
//! **What could not be dated is said, and counts as needed.** A row
//! that names a vendor and shows no date this could read may be this
//! month's charge. Leaving its vendor out would be "no invoice needed"
//! said of something not known, so the vendor is on the list, with the
//! count beside it for the owner to see.

use serde::{Deserialize, Serialize};

/// A month, as `YYYY-MM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Month {
    pub year: i32,
    pub month: u32,
}

impl Month {
    /// `YYYY-MM` and nothing else: four digits, a hyphen, two digits.
    pub fn parse(text: &str) -> Option<Month> {
        let (year, month) = text.split_once('-')?;
        if year.len() != 4 || month.len() != 2 {
            return None;
        }
        Month::of(digits(year)? as i32, digits(month)?)
    }

    fn of(year: i32, month: u32) -> Option<Month> {
        ((2000..=2100).contains(&year) && (1..=12).contains(&month))
            .then_some(Month { year, month })
    }
}

impl std::fmt::Display for Month {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}", self.year, self.month)
    }
}

/// A vendor to match, as the vault's relay lists the approved ones.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Vendor {
    /// The vendor's id, which is what a need list holds.
    pub vendor: String,
    /// Its name, for the owner's eyes.
    #[serde(default)]
    pub name: String,
    /// The text a statement shows for a charge from it. Part of what
    /// the owner approved.
    pub descriptors: Vec<String>,
}

/// One vendor a statement shows charges from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Charged {
    pub vendor: String,
    pub name: String,
    /// Rows naming it with a date in the month.
    pub in_month: usize,
    /// Rows naming it with no date that could be read.
    pub undated: usize,
}

/// What a statement says about a month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reading {
    /// The vendors with a charge in the month, or one that could not be
    /// dated: the month's need list, in the order the vendors were
    /// given.
    pub vendors: Vec<Charged>,
    /// Rows that had text at all.
    pub rows: usize,
    /// Rows with a date in the month that named no approved vendor.
    /// Charges nothing here will fetch for.
    pub unmatched_in_month: usize,
    /// Rows naming an approved vendor, dated in another month only.
    pub other_months: usize,
}

impl Reading {
    /// The need list: the vendors' ids.
    pub fn need(&self) -> Vec<String> {
        self.vendors.iter().map(|v| v.vendor.clone()).collect()
    }
}

/// Reads every row of every table against `vendors`, for `month`.
///
/// A row names a vendor when one of its cells holds one of the vendor's
/// descriptors, compared without regard to case or to how its white
/// space runs. A row is in the month when any date in it is: a charge
/// made on the last day and posted on the first shows both, and is
/// either month's.
///
/// `None` when no row has any text: a message with no table in it is
/// not a statement with no charges, and is never answered as one.
pub fn read(tables: &[Vec<Vec<String>>], vendors: &[Vendor], month: Month) -> Option<Reading> {
    let wanted: Vec<Vec<String>> = vendors
        .iter()
        .map(|v| {
            v.descriptors
                .iter()
                .map(|d| folded(d))
                // A descriptor of nothing would be held by every cell.
                .filter(|d| !d.is_empty())
                .collect()
        })
        .collect();
    let mut found: Vec<(usize, usize)> = vec![(0, 0); vendors.len()];
    let mut reading = Reading {
        vendors: Vec::new(),
        rows: 0,
        unmatched_in_month: 0,
        other_months: 0,
    };
    for row in tables.iter().flatten() {
        let cells: Vec<String> = row.iter().map(|cell| folded(cell)).collect();
        if cells.iter().all(String::is_empty) {
            continue;
        }
        reading.rows += 1;
        let months: Vec<Month> = row.iter().flat_map(|cell| dates(cell)).collect();
        // A date column often prints no year. Such a cell is read by its
        // month alone, and only when the date is all the cell holds.
        let bare: Vec<u32> = row.iter().filter_map(|cell| yearless(cell)).collect();
        let when = if months.contains(&month) || bare.contains(&month.month) {
            When::InMonth
        } else if months.is_empty() && bare.is_empty() {
            When::Undated
        } else {
            When::Another
        };
        let mut named = false;
        for (at, descriptors) in wanted.iter().enumerate() {
            let names = cells
                .iter()
                .any(|cell| descriptors.iter().any(|d| cell.contains(d.as_str())));
            if !names {
                continue;
            }
            named = true;
            match when {
                When::InMonth => found[at].0 += 1,
                When::Undated => found[at].1 += 1,
                When::Another => {}
            }
        }
        match (named, when) {
            (false, When::InMonth) => reading.unmatched_in_month += 1,
            (true, When::Another) => reading.other_months += 1,
            _ => {}
        }
    }
    reading.vendors = vendors
        .iter()
        .zip(found)
        .filter(|(_, (in_month, undated))| in_month + undated > 0)
        .map(|(v, (in_month, undated))| Charged {
            vendor: v.vendor.clone(),
            name: v.name.clone(),
            in_month,
            undated,
        })
        .collect();
    (reading.rows > 0).then_some(reading)
}

#[derive(Clone, Copy)]
enum When {
    InMonth,
    Undated,
    Another,
}

/// Text for comparing: upper case, its white space run together.
fn folded(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

fn digits(text: &str) -> Option<u32> {
    (!text.is_empty() && text.len() <= 4 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// A month by its English name or the name's first three letters or
/// more, with or without a full stop.
fn named_month(text: &str) -> Option<u32> {
    let text = text.trim_end_matches('.').to_ascii_lowercase();
    if text.len() < 3 || !text.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    MONTHS
        .iter()
        .position(|name| name.starts_with(&text))
        .map(|at| at as u32 + 1)
}

/// A year written with four digits, or, where `short` allows it, with
/// two for this century.
fn year(text: &str, short: bool) -> Option<i32> {
    match (text.len(), digits(text)?) {
        (4, y) => Some(y as i32),
        (2, y) if short => Some(2000 + y as i32),
        _ => None,
    }
}

fn day(text: &str) -> Option<u32> {
    let text = text.trim_end_matches(['.', ',']);
    let day = digits(text)?;
    (text.len() <= 2 && (1..=31).contains(&day)).then_some(day)
}

/// Three parts of a date, in any of the orders a statement writes one.
///
/// `slashed` says the parts were written with slashes. Three bare
/// numbers with a two-digit year are a date only then: written with
/// hyphens or full stops they are as likely a reference number, and
/// reading one as a date in another month would take its row's vendor
/// off the list, the one way this reader could say "not needed" of
/// something it does not know.
fn from_parts(a: &str, b: &str, c: &str, slashed: bool) -> Option<Month> {
    // 2026-12-03
    if a.len() == 4 && digits(a).is_some() {
        let (y, m) = (year(a, false)?, digits(b)?);
        day(c)?;
        return Month::of(y, m);
    }
    // 03-Dec-2026, and Dec 3 2026: a month's name makes it a date.
    if let Some(m) = named_month(b) {
        day(a)?;
        return Month::of(year(c, true)?, m);
    }
    if let Some(m) = named_month(a) {
        day(b)?;
        return Month::of(year(c, true)?, m);
    }
    // 12/03/2026: the month first, as this statement's country writes
    // it, unless the first figure cannot be a month and the second can.
    let (first, second, y) = (digits(a)?, digits(b)?, year(c, slashed)?);
    if a.len() > 2 || b.len() > 2 {
        return None;
    }
    let m = match (first, second) {
        (m, d) if (1..=12).contains(&m) && (1..=31).contains(&d) => m,
        (d, m) if (1..=12).contains(&m) && (1..=31).contains(&d) => m,
        _ => return None,
    };
    Month::of(y, m)
}

/// The month of a date written with no year, when that date is all a
/// cell holds: `12/03`, `Dec 3`, `03 Dec`. A statement's date column
/// often prints the day and leaves the year to the heading.
///
/// Only a whole cell, and only a slash or a month's name. Read out of
/// the middle of a description, `24/7` or `1/2 PRICE` would be a date
/// in some other month, and a date in another month is what takes a
/// row's vendor off the list.
fn yearless(cell: &str) -> Option<u32> {
    let words: Vec<&str> = cell
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty())
        .collect();
    let month = match words[..] {
        [one] => {
            let (m, d) = one.split_once('/')?;
            if m.len() > 2 || d.contains('/') {
                return None;
            }
            day(d)?;
            digits(m)?
        }
        [a, b] => match (named_month(a), named_month(b)) {
            (Some(m), None) => day(b).map(|_| m)?,
            (None, Some(m)) => day(a).map(|_| m)?,
            _ => return None,
        },
        _ => return None,
    };
    (1..=12).contains(&month).then_some(month)
}

/// The month of every date written in a cell.
fn dates(cell: &str) -> Vec<Month> {
    let words: Vec<&str> = cell
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty())
        .collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < words.len() {
        // One word with its own separators: 12/03/2026, 2026-12-03,
        // 03-Dec-26.
        let parts: Vec<&str> = words[at].split(['/', '-', '.']).collect();
        if let [a, b, c] = parts[..] {
            let slashed = words[at].matches('/').count() == 2;
            if let Some(month) = from_parts(a, b, c, slashed) {
                found.push(month);
                at += 1;
                continue;
            }
        }
        // Three words: Dec 3 2026, 3 December 2026.
        if let [a, b, c] = words[at..(at + 3).min(words.len())] {
            if let Some(month) = from_parts(a, b, c, false) {
                // Only a form with a month's name: three bare numbers
                // in a row are an amount and its neighbours.
                if named_month(a).is_some() || named_month(b).is_some() {
                    found.push(month);
                    at += 3;
                    continue;
                }
            }
        }
        at += 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vendor(id: &str, descriptors: &[&str]) -> Vendor {
        Vendor {
            vendor: id.into(),
            name: format!("{id} (named)"),
            descriptors: descriptors.iter().map(|d| d.to_string()).collect(),
        }
    }

    fn table(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|row| row.iter().map(|cell| cell.to_string()).collect())
            .collect()
    }

    fn december() -> Month {
        Month::parse("2026-12").unwrap()
    }

    #[test]
    fn a_month_is_four_digits_a_hyphen_and_two() {
        assert_eq!(
            Month::parse("2026-12"),
            Some(Month {
                year: 2026,
                month: 12
            })
        );
        assert_eq!(december().to_string(), "2026-12");
        for not in [
            "2026-13",
            "2026-00",
            "2026-1",
            "26-12",
            "2026/12",
            "",
            "2026-12-01",
            "1999-12",
        ] {
            assert_eq!(Month::parse(not), None, "{not}");
        }
    }

    /// The need list is the vendors with a row in the month, counted,
    /// in the order the vendors were given. A row for another month, a
    /// header, and a charge from nobody approved are not on it.
    #[test]
    fn the_vendors_with_a_charge_in_the_month_are_the_need_list() {
        let vendors = [
            vendor("acme-cloud", &["ACME*CLOUD", "ACMECLOUD.EXAMPLE"]),
            vendor("other-co", &["OTHER CO"]),
            vendor("quiet-co", &["QUIET CO"]),
        ];
        let tables = [
            table(&[&["Charges this week"]]),
            table(&[
                &["Date", "Merchant", "Amount"],
                &["12/03/2026", "acme*cloud   seattle wa", "$41.07"],
                &["12/09/2026", "AcmeCloud.Example", "$12.00"],
                &["11/28/2026", "OTHER CO", "$9.00"],
                &["12/04/2026", "A SHOP NOBODY APPROVED", "$3.50"],
                &["", " ", ""],
            ]),
        ];
        let reading = read(&tables, &vendors, december()).unwrap();
        assert_eq!(
            reading.vendors,
            [Charged {
                vendor: "acme-cloud".into(),
                name: "acme-cloud (named)".into(),
                in_month: 2,
                undated: 0,
            }]
        );
        assert_eq!(reading.need(), ["acme-cloud"]);
        assert_eq!(reading.rows, 6);
        assert_eq!(reading.unmatched_in_month, 1);
        assert_eq!(reading.other_months, 1);

        // The same statement read for November needs the other vendor.
        let november = read(&tables, &vendors, Month::parse("2026-11").unwrap()).unwrap();
        assert_eq!(november.need(), ["other-co"]);
        assert_eq!(november.other_months, 2);
    }

    /// A row that names a vendor and shows no date this reads may be
    /// the month's charge, so its vendor is needed and the count says
    /// why. A row with a date in the month and one outside it is in.
    #[test]
    fn a_charge_that_could_not_be_dated_is_needed_and_said() {
        let vendors = [
            vendor("acme-cloud", &["ACME*CLOUD"]),
            vendor("other-co", &["OTHER CO"]),
        ];
        let tables = [table(&[
            &["ACME*CLOUD", "posted last week", "$41.07"],
            &["11/30/2026", "12/01/2026", "OTHER CO", "$9.00"],
        ])];
        let reading = read(&tables, &vendors, december()).unwrap();
        assert_eq!(reading.need(), ["acme-cloud", "other-co"]);
        assert_eq!(
            (reading.vendors[0].in_month, reading.vendors[0].undated),
            (0, 1)
        );
        assert_eq!(
            (reading.vendors[1].in_month, reading.vendors[1].undated),
            (1, 0)
        );
        assert_eq!(reading.other_months, 0);

        // Nothing to match against is nothing needed, and every dated
        // row is a charge nothing fetches for.
        let none = read(&tables, &[], december()).unwrap();
        assert!(none.vendors.is_empty());
        assert_eq!(none.unmatched_in_month, 1);
        // A descriptor of nothing matches nothing.
        let blank = read(&tables, &[vendor("x", &["", "  "])], december()).unwrap();
        assert!(blank.vendors.is_empty());

        // A date column with no year is read by its month: this row is
        // December's and the next is not.
        let bare = [table(&[
            &["12/03", "ACME*CLOUD", "$41.07"],
            &["Nov 28", "OTHER CO", "$9.00"],
        ])];
        let reading = read(&bare, &vendors, december()).unwrap();
        assert_eq!(reading.need(), ["acme-cloud"]);
        assert_eq!(
            (reading.vendors[0].in_month, reading.vendors[0].undated),
            (1, 0)
        );
        assert_eq!(reading.other_months, 1);

        // No table, or tables of nothing, is not a statement with no
        // charges: there is no reading at all.
        assert_eq!(read(&[], &vendors, december()), None);
        assert_eq!(read(&[table(&[&["", " "]])], &vendors, december()), None);

        // A reference number shaped like a date with a two-digit year
        // is not one, so its row stays undated and its vendor needed.
        let numbered = [table(&[&["ACME*CLOUD", "ref 02-11-26", "$41.07"]])];
        let reading = read(&numbered, &vendors, december()).unwrap();
        assert_eq!(reading.need(), ["acme-cloud"]);
        assert_eq!(reading.vendors[0].undated, 1);
    }

    /// A date with no year is read only when it is the whole cell, and
    /// only with a slash or a month's name.
    #[test]
    fn a_date_with_no_year_is_read_only_as_a_whole_cell() {
        for written in [
            "12/03",
            "12/3",
            " 12/03 ",
            "Dec 3",
            "DEC 03",
            "03 Dec",
            "Dec. 3",
            "3 December",
        ] {
            assert_eq!(yearless(written), Some(12), "{written}");
        }
        for not in [
            "12-03",
            "12.03",
            "13/03",
            "12/32",
            "0/3",
            "12/03/2026",
            "ACME 12/03",
            "1/2 PRICE",
            "24/7",
            "Dec",
            "3",
            "May be",
            "Dec 3 2026",
            "$41.07",
            "",
        ] {
            assert_eq!(yearless(not), None, "{not}");
        }
    }

    #[test]
    fn a_date_is_read_in_the_ways_a_statement_writes_one() {
        let dec = vec![december()];
        for written in [
            "12/03/2026",
            "12/3/26",
            "2026-12-03",
            "03-Dec-2026",
            "3-Dec-26",
            "03-12-2026".replace("03-12", "12-03").as_str(),
            "Dec 3, 2026",
            "December 3 2026",
            "3 Dec 2026",
            "Dec. 3, 2026",
            "12.03.2026",
            // A day that cannot be a month puts the month second.
            "23/12/2026",
            "posted 12/03/2026 at noon",
        ] {
            assert_eq!(dates(written), dec, "{written}");
        }
        assert_eq!(
            dates("11/30/2026 to 12/01/2026"),
            [Month::parse("2026-11").unwrap(), december()]
        );
        for not in [
            "$41.07",
            "1,200.00",
            "12/2026",
            "13/13/2026",
            "0/3/2026",
            "12/03/202",
            "12 3 2026",
            // Two-digit years without slashes or a month's name.
            "12-03-26",
            "12.03.26",
            "ACME*CLOUD 4029357733",
            "May be late",
            "",
        ] {
            assert_eq!(dates(not), [], "{not}");
        }
    }
}
