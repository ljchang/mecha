//! A message's tables as rows of text, read with no model.
//!
//! For the owner's page that marks a mail as a month's card statement
//! (`docs/VAULT-DESIGN.md` §7, V19): the statement is a table in a
//! mail's body, and what is matched against it is decided by code that
//! reads cells, never by something that reads prose.
//!
//! **The parsing is the sanitizer's.** The markup is a sender's, so it
//! is first cut to the few tags that make a table and the few that
//! break a line ([`cut`], through `ammonia`, which parses as a browser
//! does and writes back well-formed markup with no attribute on
//! anything). What is scanned here is that output, never the sender's
//! bytes: every tag in it is one of a dozen known words, closed where
//! it was opened, and all else is text.
//!
//! **A table inside a table is its own table.** Mail lays pages out
//! with tables, so the one holding the figures is usually inside two
//! others. Text belongs to the innermost table it is in, and a table
//! with no text of its own is not reported.
//!
//! **Too much is refused, never cut short.** A statement read in part
//! is a month's charges with some missing and nothing to say so.

use std::collections::{HashMap, HashSet};

/// The largest body read. A statement is a few hundred rows.
pub const MAX_HTML: usize = 8 << 20;
/// The most tables, rows in all and cells in a row. Past any of them
/// the message is refused: a row or a table left out is a charge
/// missing.
pub const MAX_TABLES: usize = 256;
pub const MAX_ROWS: usize = 10_000;
pub const MAX_CELLS: usize = 64;
/// The most characters in one cell. Far above any charge's cell, on
/// purpose: mail puts its prose in cells too (a greeting, a legal
/// footer of a few thousand characters), and a bound a footer can pass
/// would refuse the whole statement for words that are no charge.
pub const MAX_CELL: usize = 64 * 1024;

/// One table: its rows, each a row's cells as text.
pub type Table = Vec<Vec<String>>;

/// Why a body's tables were not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TooMuch {
    Html(usize),
    Tables,
    Rows,
    Cells,
    Cell,
}

impl std::fmt::Display for TooMuch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TooMuch::Html(len) => write!(
                f,
                "the message's body is {len} bytes, more than the {MAX_HTML} read for tables"
            ),
            TooMuch::Tables => write!(f, "the message has more than {MAX_TABLES} tables"),
            TooMuch::Rows => write!(f, "the message's tables have more than {MAX_ROWS} rows"),
            TooMuch::Cells => write!(f, "a row has more than {MAX_CELLS} cells"),
            TooMuch::Cell => write!(f, "a cell has more than {MAX_CELL} characters"),
        }
    }
}

/// The tags that end a run of text without being a cell: two words on
/// either side of one are two words.
const BREAKS: [&str; 12] = [
    "br", "p", "div", "li", "ul", "ol", "h1", "h2", "h3", "h4", "h5", "h6",
];

/// The sender's markup cut to tables and line breaks, as well-formed
/// markup with no attributes.
fn cut(html: &str) -> String {
    let mut tags: HashSet<&str> = HashSet::from(["table", "tr", "td", "th"]);
    tags.extend(BREAKS);
    ammonia::Builder::default()
        .tags(tags)
        .generic_attributes(HashSet::new())
        .tag_attributes(HashMap::new())
        .link_rel(None)
        .clean(html)
        .to_string()
}

/// Text as the sanitizer wrote it, back to the characters it stands
/// for. It writes these five and no other reference.
fn unescaped(text: &str) -> String {
    text.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// A table being read: the rows it has, the row open in it, and the
/// cell open in that row.
#[derive(Default)]
struct Open {
    rows: Table,
    row: Option<Vec<String>>,
    cell: Option<String>,
}

impl Open {
    fn end_cell(&mut self) -> Result<(), TooMuch> {
        let Some(cell) = self.cell.take() else {
            return Ok(());
        };
        let text = cell.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.chars().count() > MAX_CELL {
            return Err(TooMuch::Cell);
        }
        let row = self.row.get_or_insert_with(Vec::new);
        if row.len() == MAX_CELLS {
            return Err(TooMuch::Cells);
        }
        row.push(text);
        Ok(())
    }

    fn end_row(&mut self) -> Result<(), TooMuch> {
        self.end_cell()?;
        if let Some(row) = self.row.take() {
            // A row of nothing is spacing, not a row.
            if row.iter().any(|cell| !cell.is_empty()) {
                self.rows.push(row);
            }
        }
        Ok(())
    }
}

/// Every table in a message's body that has text of its own, in the
/// order each one ends, so a table comes before the one it is inside
/// (innermost first). Each row's cells are plain text with its white
/// space run together.
pub fn tables(html: &str) -> Result<Vec<Table>, TooMuch> {
    if html.len() > MAX_HTML {
        return Err(TooMuch::Html(html.len()));
    }
    let cut = cut(html);
    let mut done: Vec<Table> = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    let mut rows = 0usize;
    let mut rest = cut.as_str();
    while !rest.is_empty() {
        let Some(at) = rest.find('<') else {
            text(&mut open, rest);
            break;
        };
        text(&mut open, &rest[..at]);
        // The sanitizer escapes every `<` in text, so this one opens a
        // tag and a `>` closes it.
        let Some(end) = rest[at..].find('>') else {
            break;
        };
        let tag = rest[at + 1..at + end].trim().trim_end_matches('/').trim();
        rest = &rest[at + end + 1..];
        match tag {
            "table" => open.push(Open::default()),
            "/table" => {
                let Some(mut table) = open.pop() else {
                    continue;
                };
                table.end_row()?;
                if !table.rows.is_empty() {
                    rows += table.rows.len();
                    if rows > MAX_ROWS {
                        return Err(TooMuch::Rows);
                    }
                    if done.len() == MAX_TABLES {
                        return Err(TooMuch::Tables);
                    }
                    done.push(table.rows);
                }
            }
            "tr" => {
                if let Some(table) = open.last_mut() {
                    table.end_row()?;
                    table.row = Some(Vec::new());
                }
            }
            "/tr" => {
                if let Some(table) = open.last_mut() {
                    table.end_row()?;
                }
            }
            "td" | "th" => {
                if let Some(table) = open.last_mut() {
                    table.end_cell()?;
                    table.cell = Some(String::new());
                }
            }
            "/td" | "/th" => {
                if let Some(table) = open.last_mut() {
                    table.end_cell()?;
                }
            }
            // A line break of some kind: the words on either side of it
            // are apart.
            _ => text(&mut open, " "),
        }
    }
    Ok(done)
}

/// Text, into the cell open in the innermost table. Text outside any
/// cell is not a table's.
fn text(open: &mut [Open], text: &str) {
    if let Some(cell) = open.last_mut().and_then(|table| table.cell.as_mut()) {
        cell.push_str(&unescaped(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(table: &Table) -> Vec<Vec<&str>> {
        table
            .iter()
            .map(|row| row.iter().map(String::as_str).collect())
            .collect()
    }

    /// The shape a statement arrives in: a table of figures inside the
    /// tables that lay the page out, with markup inside the cells.
    #[test]
    fn the_table_inside_the_layout_is_read_as_its_own_rows() {
        let html = r#"<html><body><table width="600"><tr><td>
            <p>Charges this week</p>
            <table border="1" style="color:red">
              <thead><tr><th>Date</th><th>Merchant</th><th>Amount</th></tr></thead>
              <tbody>
              <tr><td>12/03/2026</td><td><b>ACME&nbsp;CLOUD</b><br>SEATTLE WA</td><td align="right">$41.07</td></tr>
              <tr><td>12/04/2026</td><td><a href="https://example.com/x">OTHER &amp; CO</a></td><td>$<span>1,2</span><span>00.00</span></td></tr>
              <tr><td>&nbsp;</td><td></td><td> </td></tr>
              </tbody>
            </table>
            </td></tr></table></body></html>"#;
        let found = tables(html).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(
            rows(&found[0]),
            [
                vec!["Date", "Merchant", "Amount"],
                // A line break parts two words; markup inside a word
                // does not.
                vec!["12/03/2026", "ACME CLOUD SEATTLE WA", "$41.07"],
                vec!["12/04/2026", "OTHER & CO", "$1,200.00"],
            ]
        );
        // The layout table keeps its own words and none of the inner
        // table's.
        assert_eq!(rows(&found[1]), [vec!["Charges this week"]]);
    }

    /// What a sender writes to be run or hidden is not a cell's text,
    /// and markup written as text stays text.
    #[test]
    fn nothing_but_a_cells_words_is_read() {
        let html = "<table><tr><td>A<script>steal()</script><style>td{}</style><!-- note -->B</td>\
                    <td>&lt;table&gt;&lt;tr&gt;</td><td onclick=\"x()\">1 &lt; 2</td></tr></table>";
        let found = tables(html).unwrap();
        assert_eq!(rows(&found[0]), [vec!["AB", "<table><tr>", "1 < 2"]]);
    }

    /// Markup that never closes what it opens still ends, and a message
    /// with no table has none.
    #[test]
    fn broken_markup_is_read_as_a_browser_would_and_no_table_is_none() {
        let found = tables("<table><tr><td>one<td>two<tr><td>three").unwrap();
        assert_eq!(rows(&found[0]), [vec!["one", "two"], vec!["three"]]);
        assert!(tables("<p>hello</p>").unwrap().is_empty());
        assert!(tables("").unwrap().is_empty());
        assert!(tables("<table><tr><td> </td></tr></table>")
            .unwrap()
            .is_empty());
    }

    /// A cell of prose beside the figures does not cost the figures:
    /// mail puts a greeting and a legal footer in cells of their own.
    #[test]
    fn a_long_cell_of_prose_does_not_cost_the_statement_its_rows() {
        let prose = "Please do not reply to this message. ".repeat(60);
        assert!(prose.len() > 2000);
        let html = format!(
            "<table><tr><td><p>{prose}</p></td></tr><tr><td><table>\
             <tr><td>12/03/2026</td><td>ACME CLOUD</td><td>$41.07</td></tr>\
             </table></td></tr></table>"
        );
        let found = tables(&html).unwrap();
        assert_eq!(
            rows(&found[0]),
            [vec!["12/03/2026", "ACME CLOUD", "$41.07"]]
        );
        assert_eq!(found[1][0][0], prose.trim());
    }

    /// Too much is refused whole: a statement cut short would be a
    /// month with charges missing.
    #[test]
    fn too_much_is_refused_and_never_cut_short() {
        let long = format!(
            "<table><tr><td>{}</td></tr></table>",
            "x".repeat(MAX_CELL + 1)
        );
        assert_eq!(tables(&long), Err(TooMuch::Cell));
        let wide = format!(
            "<table><tr>{}</tr></table>",
            "<td>x</td>".repeat(MAX_CELLS + 1)
        );
        assert_eq!(tables(&wide), Err(TooMuch::Cells));
        let tall = format!(
            "<table>{}</table>",
            "<tr><td>x</td></tr>".repeat(MAX_ROWS + 1)
        );
        assert_eq!(tables(&tall), Err(TooMuch::Rows));
        let many = "<table><tr><td>x</td></tr></table>".repeat(MAX_TABLES + 1);
        assert_eq!(tables(&many), Err(TooMuch::Tables));
        let big = " ".repeat(MAX_HTML + 1);
        assert_eq!(tables(&big), Err(TooMuch::Html(MAX_HTML + 1)));
        // At each bound, it is read.
        let fits = format!("<table><tr><td>{}</td></tr></table>", "x".repeat(MAX_CELL));
        assert_eq!(tables(&fits).unwrap()[0][0][0].len(), MAX_CELL);
    }
}
