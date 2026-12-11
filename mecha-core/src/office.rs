//! Spreadsheets and Word files, read as text: the `.xlsx` and `.docx` half
//! of `document_read`.
//!
//! Both are a zip of XML. Neither has pages, a text layer or anything to
//! OCR, so they do not go through [`crate::document::Extractor`]: a workbook
//! is its cells, sheet by sheet, and a Word file is its paragraphs.
//!
//! **Why this exists.** Code mode's interpreter is not CPython: it has no
//! `zipfile`, no `openpyxl` and nothing can be installed into it. On
//! 2026-12-11 a run handed a spreadsheet tried five programs against it and
//! then fell back to `shell`. A read-only tool is a function every program
//! already has, so the format is read here.
//!
//! **Parsed in-process, so bounded here.** The file is someone else's bytes
//! and this is the harness's own address space (poppler runs confined
//! because it is C++; this is safe Rust, as the image decode is). What is
//! left is exhaustion, and each way in has a cap:
//!
//! - **Decompression.** Every entry is inflated through a `take`, never to
//!   its end: one entry at most [`MAX_ENTRY_BYTES`], one file at most
//!   [`MAX_TOTAL_BYTES`]. The sizes a zip declares are not believed.
//! - **Entity expansion.** The XML reader knows the five predefined
//!   entities and numeric references, and refuses a `<!DOCTYPE`: a file
//!   cannot define an entity, so it cannot define one that expands.
//! - **Output.** Rows, columns and cell text are capped, and every cap that
//!   bit is said in the result — a truncated sheet that reads as a whole
//!   one is a wrong answer about someone's money.
//!
//! Nothing here touches the filesystem or the network: bytes in, text out.

use anyhow::{anyhow, bail, Result};
use std::collections::BTreeMap;
use std::io::Read;

/// The most one zip entry may inflate to.
pub const MAX_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
/// The most one file's entries may inflate to, together.
pub const MAX_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
/// Entries a zip may list. An office file has tens.
const MAX_ENTRIES: usize = 10_000;
/// Rows of one sheet that are rendered.
pub const MAX_ROWS: usize = 5_000;
/// Columns of one row that are rendered.
pub const MAX_COLS: usize = 256;
/// Characters of one cell that are rendered.
pub const MAX_CELL_CHARS: usize = 2_000;
/// Characters of a Word file that are rendered.
pub const MAX_DOC_CHARS: usize = 400_000;
/// The most shared strings a workbook may hold.
pub const MAX_SHARED_STRINGS: usize = 2_000_000;
/// How much of a cell's raw text is gathered before it is cut to
/// [`MAX_CELL_CHARS`]: every char of a kept cell fits in this many bytes.
const CELL_RAW_BYTES: usize = MAX_CELL_CHARS * 4;
/// The most sheets a workbook may list.
pub const MAX_SHEETS: usize = 500;
/// The most text one workbook read renders, over all its sheets. The three
/// caps above bound a row, a column and a cell; multiplied they are
/// gigabytes, so this is the bound on the whole (review of #991).
pub const MAX_BOOK_BYTES: usize = 1_000_000;

/// Which office format a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Xlsx,
    Docx,
}

/// Whether `bytes` open like a zip at all — the one question the caller asks
/// before choosing this module over the PDF and image path.
pub fn looks_like_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

/// What `bytes` are, by what the archive holds and never by the file's name.
/// A refusal that names a part of the archive. A part's name can be the
/// file's own words (a sheet's path comes out of the workbook's
/// relationships), so this is the one kind of refusal a caller must treat
/// as outside content. Every other refusal here is this module's sentence
/// about the file and quotes nothing from it.
#[derive(Debug)]
struct PartError(String);

impl std::fmt::Display for PartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PartError {}

fn part(message: String) -> anyhow::Error {
    anyhow::Error::new(PartError(message))
}

/// Whether a path is named like a file this module reads. For a pointer in
/// another tool's refusal only: [`read`] goes by the bytes, never the name.
pub fn has_office_extension(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("xlsx") || e.eq_ignore_ascii_case("docx"))
}

/// Whether a refusal from [`read`] carries words out of the file.
pub fn quotes_file(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<PartError>())
}

pub fn kind_of(bytes: &[u8]) -> Result<Kind> {
    let zip = Zip::open(bytes)?;
    if zip.has("xl/workbook.xml") {
        return Ok(Kind::Xlsx);
    }
    if zip.has("word/document.xml") {
        return Ok(Kind::Docx);
    }
    if zip.has("ppt/presentation.xml") {
        bail!("a PowerPoint file, which this build does not read — export it to PDF");
    }
    if zip.has("mimetype") {
        bail!(
            "an OpenDocument file, which this build does not read — save it as .xlsx, .docx or PDF"
        );
    }
    bail!("a zip archive that is neither a spreadsheet (.xlsx) nor a Word file (.docx)")
}

/// Read `bytes` as the office file they are and render it as text.
/// `sheets` is the caller's page spec (`all`, `2`, `1-3`), read as sheet
/// numbers for a workbook and ignored for a Word file, which has no pages.
pub fn read(bytes: &[u8], shown: &str, sheets: &str) -> Result<String> {
    match kind_of(bytes)? {
        Kind::Xlsx => read_xlsx(bytes, shown, sheets),
        Kind::Docx => read_docx(bytes, shown),
    }
}

// ── The zip ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
struct Entry {
    method: u16,
    compressed: usize,
    local: usize,
}

/// A zip's central directory, and bounded reads of its entries.
struct Zip<'a> {
    bytes: &'a [u8],
    entries: BTreeMap<String, Entry>,
    /// What may still be inflated from this file.
    budget: std::cell::Cell<u64>,
}

fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    let s = b
        .get(at..at + 2)
        .ok_or_else(|| anyhow!("the zip is cut short"))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    let s = b
        .get(at..at + 4)
        .ok_or_else(|| anyhow!("the zip is cut short"))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

impl<'a> Zip<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self> {
        const EOCD: [u8; 4] = *b"PK\x05\x06";
        const CENTRAL: u32 = 0x0201_4b50;
        // The end record is the last 22 bytes plus a comment of at most 64 KB.
        let floor = bytes.len().saturating_sub(22 + 65_535);
        let eocd = (floor..=bytes.len().saturating_sub(22))
            .rev()
            .find(|&i| bytes.get(i..i + 4) == Some(&EOCD[..]))
            .ok_or_else(|| anyhow!("not a readable zip (no end-of-archive record)"))?;
        let count = u16_at(bytes, eocd + 10)? as usize;
        let dir_at = u32_at(bytes, eocd + 16)?;
        if count == 0xFFFF || dir_at == 0xFFFF_FFFF {
            bail!("a zip64 archive, which this build does not read");
        }
        if count > MAX_ENTRIES {
            bail!("the zip lists {count} entries; at most {MAX_ENTRIES} are read");
        }
        let mut entries = BTreeMap::new();
        let mut at = dir_at as usize;
        for _ in 0..count {
            if u32_at(bytes, at)? != CENTRAL {
                bail!("the zip's directory is damaged");
            }
            let flags = u16_at(bytes, at + 8)?;
            let method = u16_at(bytes, at + 10)?;
            let compressed = u32_at(bytes, at + 20)? as usize;
            let name_len = u16_at(bytes, at + 28)? as usize;
            let extra_len = u16_at(bytes, at + 30)? as usize;
            let comment_len = u16_at(bytes, at + 32)? as usize;
            let local = u32_at(bytes, at + 42)? as usize;
            let name = bytes
                .get(at + 46..at + 46 + name_len)
                .ok_or_else(|| anyhow!("the zip is cut short"))?;
            if flags & 1 != 0 {
                bail!("the file is password-protected, so it cannot be read");
            }
            // A name that is not UTF-8 is none of the parts read here.
            if let Ok(name) = std::str::from_utf8(name) {
                entries.insert(
                    name.to_string(),
                    Entry {
                        method,
                        compressed,
                        local,
                    },
                );
            }
            at += 46 + name_len + extra_len + comment_len;
        }
        Ok(Zip {
            bytes,
            entries,
            budget: std::cell::Cell::new(MAX_TOTAL_BYTES),
        })
    }

    fn has(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    /// One entry, inflated, as UTF-8 text. `None` when the archive has no
    /// such entry; an error when it is there and cannot be read whole.
    fn text(&self, name: &str) -> Result<Option<String>> {
        const LOCAL: u32 = 0x0403_4b50;
        let Some(e) = self.entries.get(name) else {
            return Ok(None);
        };
        if u32_at(self.bytes, e.local)? != LOCAL {
            return Err(part(format!("the zip's entry `{name}` is damaged")));
        }
        let name_len = u16_at(self.bytes, e.local + 26)? as usize;
        let extra_len = u16_at(self.bytes, e.local + 28)? as usize;
        let start = e.local + 30 + name_len + extra_len;
        let data = start
            .checked_add(e.compressed)
            .and_then(|end| self.bytes.get(start..end))
            .ok_or_else(|| part(format!("the zip's entry `{name}` is cut short")))?;
        let limit = MAX_ENTRY_BYTES.min(self.budget.get());
        let mut out = Vec::new();
        // One byte over is how "more than the limit" is told from "exactly it".
        match e.method {
            0 => data.take(limit + 1).read_to_end(&mut out),
            8 => flate2::read::DeflateDecoder::new(data)
                .take(limit + 1)
                .read_to_end(&mut out),
            m => {
                return Err(part(format!(
                    "the zip's entry `{name}` uses compression method {m}, which is not read"
                )))
            }
        }
        .map_err(|e| part(format!("the zip's entry `{name}` does not inflate: {e}")))?;
        if out.len() as u64 > limit {
            return Err(part(format!(
                "`{name}` inflates past {} MB, so the file is not read (a file this dense is \
                 either enormous or built to be)",
                limit / (1024 * 1024)
            )));
        }
        self.budget.set(self.budget.get() - out.len() as u64);
        let text = String::from_utf8(out)
            .map_err(|_| part(format!("`{name}` is not UTF-8 text, so it is not read")))?;
        Ok(Some(text))
    }
}

// ── The XML ─────────────────────────────────────────────────────────────

/// One piece of an XML file. Names are local names: `w:t` and `t` are both
/// `t`, since writers disagree on prefixes and these formats never reuse a
/// local name across the namespaces read here.
#[derive(Debug, PartialEq)]
enum Tok<'a> {
    /// `<name attrs>`, and `<name attrs/>` with `empty`.
    Open {
        name: &'a str,
        attrs: &'a str,
        empty: bool,
    },
    Close(&'a str),
    /// Character data, entities still encoded ([`decode`]).
    Text(&'a str),
    /// A CDATA section's content, which is literal.
    Literal(&'a str),
}

/// A reader of the XML these files hold: elements, attributes and text.
/// Comments and processing instructions are skipped, and a document type
/// declaration is refused, which is what keeps entities to the fixed set.
struct Xml<'a> {
    s: &'a str,
    at: usize,
}

fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, n)| n)
}

impl<'a> Xml<'a> {
    fn new(s: &'a str) -> Self {
        Xml {
            s: s.strip_prefix('\u{feff}').unwrap_or(s),
            at: 0,
        }
    }

    fn skip_past(&mut self, end: &str) -> Result<()> {
        let rest = &self.s[self.at..];
        let i = rest
            .find(end)
            .ok_or_else(|| anyhow!("the XML is cut short"))?;
        self.at += i + end.len();
        Ok(())
    }

    fn next(&mut self) -> Result<Option<Tok<'a>>> {
        loop {
            let rest = &self.s[self.at..];
            if rest.is_empty() {
                return Ok(None);
            }
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                self.at += end;
                return Ok(Some(Tok::Text(&rest[..end])));
            }
            if rest.starts_with("<!--") {
                self.skip_past("-->")?;
                continue;
            }
            if rest.starts_with("<?") {
                self.skip_past("?>")?;
                continue;
            }
            if let Some(body) = rest.strip_prefix("<![CDATA[") {
                let end = body
                    .find("]]>")
                    .ok_or_else(|| anyhow!("the XML is cut short"))?;
                self.at += "<![CDATA[".len() + end + "]]>".len();
                return Ok(Some(Tok::Literal(&body[..end])));
            }
            if rest.starts_with("<!") {
                bail!("the XML declares a document type, which is refused (it is how a file defines its own entities)");
            }
            // A tag ends at the first `>` outside a quoted attribute value.
            let mut quote = None;
            let mut end = None;
            for (i, c) in rest.char_indices().skip(1) {
                match (quote, c) {
                    (None, '"' | '\'') => quote = Some(c),
                    (Some(q), c) if c == q => quote = None,
                    (None, '>') => {
                        end = Some(i);
                        break;
                    }
                    _ => {}
                }
            }
            let end = end.ok_or_else(|| anyhow!("the XML is cut short"))?;
            let tag = &rest[1..end];
            self.at += end + 1;
            if let Some(name) = tag.strip_prefix('/') {
                return Ok(Some(Tok::Close(local(name.trim()))));
            }
            let (tag, empty) = match tag.strip_suffix('/') {
                Some(t) => (t, true),
                None => (tag, false),
            };
            let split = tag.find(char::is_whitespace).unwrap_or(tag.len());
            return Ok(Some(Tok::Open {
                name: local(&tag[..split]),
                attrs: &tag[split..],
                empty,
            }));
        }
    }
}

/// The value of attribute `key` in a tag's attribute text, decoded. `key`
/// is matched whole (`r:id` is not `id`).
fn attr(attrs: &str, key: &str) -> Option<String> {
    let mut rest = attrs;
    loop {
        rest = rest.trim_start();
        let eq = rest.find('=')?;
        let name = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let body = &after[1..];
        let close = body.find(quote)?;
        if name == key {
            return Some(decode(&body[..close]));
        }
        rest = &body[close + 1..];
    }
}

/// Character data with its references resolved: the five predefined
/// entities and numeric ones. Anything else is left as written — there is
/// no table a file could have added to.
fn decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        // The `;` is looked for in the next few bytes only. Searching the
        // whole tail made a run of bare `&` quadratic: megabytes of them
        // deflate to nothing and would spin a thread no timeout stops
        // (review of #991).
        let semi = tail.bytes().take(11).position(|b| b == b';');
        let known = semi.and_then(|semi| {
            let name = &tail[1..semi];
            let ch = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => name
                    .strip_prefix("#x")
                    .or_else(|| name.strip_prefix("#X"))
                    .map(|h| u32::from_str_radix(h, 16))
                    .or_else(|| name.strip_prefix('#').map(str::parse))
                    .and_then(|n| n.ok())
                    .and_then(char::from_u32),
            };
            ch.map(|c| (c, semi))
        });
        match known {
            Some((c, semi)) => {
                out.push(c);
                rest = &tail[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

// ── The workbook ────────────────────────────────────────────────────────

/// A cell's text for one line of a tab-separated row: no tab or newline of
/// its own, and no longer than [`MAX_CELL_CHARS`].
fn cell_text(s: &str) -> String {
    let mut out: String = s
        .chars()
        .take(MAX_CELL_CHARS)
        .map(|c| {
            if matches!(c, '\t' | '\n' | '\r') {
                ' '
            } else {
                c
            }
        })
        .collect();
    if s.chars().nth(MAX_CELL_CHARS).is_some() {
        out.push('…');
    }
    out
}

/// The strings cells point into (`xl/sharedStrings.xml`), in order. A rich
/// string is its runs joined; phonetic guides (`rPh`) are not the text.
fn shared_strings(xml: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut x = Xml::new(xml);
    let (mut cur, mut in_t, mut phonetic) = (None::<String>, false, 0u32);
    while let Some(tok) = x.next()? {
        match tok {
            Tok::Open {
                name: "si", empty, ..
            } => {
                // Asked here too: the self-closing form never reaches
                // `Close`, and it counts all the same (review of #991).
                if out.len() >= MAX_SHARED_STRINGS {
                    bail!(
                        "the workbook has more than {MAX_SHARED_STRINGS} shared strings, which \
                         is not read"
                    );
                }
                if empty {
                    out.push(String::new());
                } else {
                    cur = Some(String::new());
                }
            }
            // Past what a cell shows, a string's text is not gathered.
            Tok::Text(_) | Tok::Literal(_)
                if cur.as_ref().is_some_and(|c| c.len() > CELL_RAW_BYTES) => {}
            Tok::Close("si") => {
                if out.len() >= MAX_SHARED_STRINGS {
                    bail!(
                        "the workbook has more than {MAX_SHARED_STRINGS} shared strings, which \
                         is not read"
                    );
                }
                // Kept as the cell it will be shown as: a cell is rendered
                // once here, not once per cell that points at it. One long
                // string behind thousands of cells was the whole cost of a
                // read (review of #991).
                out.push(cell_text(&cur.take().unwrap_or_default()));
            }
            Tok::Open {
                name: "rPh",
                empty: false,
                ..
            } => phonetic += 1,
            Tok::Close("rPh") => phonetic = phonetic.saturating_sub(1),
            Tok::Open {
                name: "t",
                empty: false,
                ..
            } => in_t = true,
            Tok::Close("t") => in_t = false,
            Tok::Text(t) if in_t && phonetic == 0 => {
                if let Some(c) = cur.as_mut() {
                    c.push_str(&decode(t));
                }
            }
            Tok::Literal(t) if in_t && phonetic == 0 => {
                if let Some(c) = cur.as_mut() {
                    c.push_str(t);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Whether a number format shows a date or a time. The built-in ids are
/// fixed by the format; a custom code does if it has a date or time letter
/// outside its quoted text and bracketed parts.
fn is_date_format(id: u32, code: Option<&str>) -> bool {
    if matches!(id, 14..=22 | 27..=36 | 45..=47 | 50..=58) {
        return true;
    }
    let Some(code) = code else { return false };
    let (mut quoted, mut bracket) = (false, false);
    let mut prev = '\0';
    for c in code.chars() {
        match c {
            '"' => quoted = !quoted,
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            _ if quoted || bracket || prev == '\\' => {}
            'd' | 'D' | 'y' | 'Y' | 'h' | 'H' | 's' | 'S' | 'm' | 'M' => return true,
            _ => {}
        }
        prev = c;
    }
    false
}

/// For each cell style index, whether it formats a date (`xl/styles.xml`).
fn date_styles(xml: &str) -> Result<Vec<bool>> {
    let mut custom: BTreeMap<u32, String> = BTreeMap::new();
    let mut xfs = Vec::new();
    let mut in_cell_xfs = false;
    let mut x = Xml::new(xml);
    while let Some(tok) = x.next()? {
        match tok {
            Tok::Open {
                name: "numFmt",
                attrs,
                ..
            } => {
                if let (Some(id), Some(code)) = (
                    attr(attrs, "numFmtId").and_then(|v| v.parse().ok()),
                    attr(attrs, "formatCode"),
                ) {
                    custom.insert(id, code);
                }
            }
            Tok::Open {
                name: "cellXfs",
                empty: false,
                ..
            } => in_cell_xfs = true,
            Tok::Close("cellXfs") => in_cell_xfs = false,
            Tok::Open {
                name: "xf", attrs, ..
            } if in_cell_xfs => {
                let id = attr(attrs, "numFmtId")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                xfs.push(is_date_format(id, custom.get(&id).map(String::as_str)));
            }
            _ => {}
        }
    }
    Ok(xfs)
}

/// A date serial as ISO text: `2026-07-01`, with `HH:MM:SS` when the serial
/// has a time of day, and the time alone for a serial under one day. `None`
/// for a serial no calendar holds, which is then shown as the number it is.
fn serial_to_iso(serial: f64, date1904: bool) -> Option<String> {
    if !serial.is_finite() || !(0.0..2_958_466.0).contains(&serial) {
        return None;
    }
    let days = serial.floor();
    let secs = ((serial - days) * 86_400.0).round() as i64;
    let (days, secs) = if secs >= 86_400 {
        (days as i64 + 1, 0)
    } else {
        (days as i64, secs)
    };
    let clock = format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60);
    if days == 0 {
        return Some(clock);
    }
    // 1900 system: day 1 is 1900-01-01 and the format counts a 29 February
    // 1900 that never was, so from 1 March 1900 on the epoch is 1899-12-30.
    let epoch = if date1904 {
        chrono::NaiveDate::from_ymd_opt(1904, 1, 1)?
    } else if days < 60 {
        chrono::NaiveDate::from_ymd_opt(1899, 12, 31)?
    } else {
        chrono::NaiveDate::from_ymd_opt(1899, 12, 30)?
    };
    let date = epoch.checked_add_days(chrono::Days::new(days as u64))?;
    Some(if secs == 0 {
        date.format("%Y-%m-%d").to_string()
    } else {
        format!("{} {clock}", date.format("%Y-%m-%d"))
    })
}

/// The zero-based column of a cell reference (`A1` → 0, `AB12` → 27).
fn column_of(reference: &str) -> Option<usize> {
    let mut n = 0usize;
    let mut any = false;
    for c in reference.chars() {
        if !c.is_ascii_alphabetic() {
            break;
        }
        n = n
            .checked_mul(26)?
            .checked_add((c.to_ascii_uppercase() as u8 - b'A') as usize + 1)?;
        any = true;
    }
    any.then(|| n - 1)
}

/// One sheet's cells, and what the caps left out.
#[derive(Debug, Default)]
struct Sheet {
    rows: Vec<Vec<String>>,
    /// Rows in the file past [`MAX_ROWS`].
    rows_dropped: usize,
    /// Whether any row had a cell past [`MAX_COLS`].
    cols_dropped: bool,
    /// Whether the workbook's text budget ran out in this sheet: rows and
    /// cells after that are counted or dropped, never kept.
    budget_spent: bool,
}

fn sheet_cells(
    xml: &str,
    strings: &[String],
    dates: &[bool],
    date1904: bool,
    budget: &mut usize,
) -> Result<Sheet> {
    let mut sheet = Sheet::default();
    // One more row is kept: under the row cap, and a byte left to say it in.
    fn room(sheet: &Sheet, budget: usize) -> bool {
        sheet.rows.len() < MAX_ROWS && budget > 0
    }
    let mut x = Xml::new(xml);
    // The row being built, and the 1-based number the file gives it.
    let mut row: Option<Vec<String>> = None;
    let mut next_row = 1usize;
    // The cell being built: column, type, style, and its value so far.
    let mut cell: Option<(usize, String, usize, String)> = None;
    let mut next_col = 0usize;
    let mut in_value = false;
    while let Some(tok) = x.next()? {
        match tok {
            Tok::Open {
                name: "row",
                attrs,
                empty,
            } => {
                let number = attr(attrs, "r")
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|&n| n >= next_row)
                    .unwrap_or(next_row);
                // Rows the file skips are blank lines, so line n is row n —
                // up to the cap, past which only the count is kept.
                while next_row < number && room(&sheet, *budget) {
                    *budget -= 1;
                    sheet.rows.push(Vec::new());
                    next_row += 1;
                }
                next_row = number + 1;
                next_col = 0;
                if empty {
                    if room(&sheet, *budget) {
                        *budget -= 1;
                        sheet.rows.push(Vec::new());
                    } else {
                        sheet.rows_dropped += 1;
                    }
                } else {
                    row = Some(Vec::new());
                }
            }
            Tok::Close("row") => {
                if let Some(r) = row.take() {
                    if room(&sheet, *budget) {
                        // The line's tabs and its newline.
                        *budget = budget.saturating_sub(r.len().max(1));
                        sheet.rows.push(r);
                    } else {
                        sheet.rows_dropped += 1;
                    }
                }
            }
            Tok::Open {
                name: "c",
                attrs,
                empty,
            } if row.is_some() => {
                let col = attr(attrs, "r")
                    .as_deref()
                    .and_then(column_of)
                    .unwrap_or(next_col);
                next_col = col + 1;
                if !empty {
                    let kind = attr(attrs, "t").unwrap_or_default();
                    let style = attr(attrs, "s").and_then(|v| v.parse().ok()).unwrap_or(0);
                    cell = Some((col, kind, style, String::new()));
                }
            }
            Tok::Close("c") => {
                let (Some((col, kind, style, raw)), Some(r)) = (cell.take(), row.as_mut()) else {
                    continue;
                };
                if col >= MAX_COLS {
                    sheet.cols_dropped = true;
                    continue;
                }
                // Both caps are asked before the cell is rendered: a row
                // past the cap is counted, not kept, and a read with no
                // budget left keeps nothing more. Rendering first made the
                // work a file could ask for far larger than what was kept.
                if sheet.rows.len() >= MAX_ROWS {
                    continue;
                }
                if *budget == 0 {
                    sheet.budget_spent = true;
                    continue;
                }
                let shown = match kind.as_str() {
                    // Already cut to a cell by `shared_strings`.
                    "s" => raw
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| strings.get(i))
                        .cloned()
                        .unwrap_or_default(),
                    "b" => if raw.trim() == "1" { "TRUE" } else { "FALSE" }.to_string(),
                    "str" | "inlineStr" | "e" | "d" => raw,
                    _ => {
                        let is_date = dates.get(style).copied().unwrap_or(false);
                        raw.trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|_| is_date)
                            .and_then(|n| serial_to_iso(n, date1904))
                            .unwrap_or(raw)
                    }
                };
                let text = if kind == "s" {
                    shown
                } else {
                    cell_text(&shown)
                };
                if text.len() > *budget {
                    sheet.budget_spent = true;
                    *budget = 0;
                    continue;
                }
                *budget -= text.len();
                if r.len() <= col {
                    r.resize(col + 1, String::new());
                }
                r[col] = text;
            }
            // A value (`v`) or an inline string's text (`is` › `t`). A
            // formula (`f`) is not the value; its cached result is.
            Tok::Open {
                name: "v" | "t",
                empty: false,
                ..
            } if cell.is_some() => in_value = true,
            Tok::Close("v" | "t") => in_value = false,
            Tok::Text(t) if in_value => {
                if let Some(c) = cell.as_mut().filter(|c| c.3.len() <= CELL_RAW_BYTES) {
                    c.3.push_str(&decode(t));
                }
            }
            Tok::Literal(t) if in_value => {
                if let Some(c) = cell.as_mut().filter(|c| c.3.len() <= CELL_RAW_BYTES) {
                    c.3.push_str(t);
                }
            }
            _ => {}
        }
    }
    // Trailing blank rows are formatting, not data — unless rows were cut
    // after them, when they are the gap before what is not shown.
    while sheet.rows_dropped == 0
        && sheet
            .rows
            .last()
            .is_some_and(|r| r.iter().all(String::is_empty))
    {
        sheet.rows.pop();
    }
    Ok(sheet)
}

/// The workbook's sheets in tab order: `(name, path inside the zip)`.
fn sheet_list(zip: &Zip) -> Result<(Vec<(String, String)>, bool)> {
    let workbook = zip
        .text("xl/workbook.xml")?
        .ok_or_else(|| anyhow!("the workbook has no xl/workbook.xml"))?;
    let mut targets: BTreeMap<String, String> = BTreeMap::new();
    if let Some(rels) = zip.text("xl/_rels/workbook.xml.rels")? {
        let mut x = Xml::new(&rels);
        while let Some(tok) = x.next()? {
            if let Tok::Open {
                name: "Relationship",
                attrs,
                ..
            } = tok
            {
                if let (Some(id), Some(target)) = (attr(attrs, "Id"), attr(attrs, "Target")) {
                    let path = match target.strip_prefix('/') {
                        Some(abs) => abs.to_string(),
                        None => format!("xl/{target}"),
                    };
                    targets.insert(id, path);
                }
            }
        }
    }
    let mut sheets = Vec::new();
    let mut date1904 = false;
    let mut x = Xml::new(&workbook);
    while let Some(tok) = x.next()? {
        match tok {
            Tok::Open {
                name: "workbookPr",
                attrs,
                ..
            } => {
                date1904 = matches!(attr(attrs, "date1904").as_deref(), Some("1" | "true"));
            }
            Tok::Open {
                name: "sheet",
                attrs,
                ..
            } => {
                let name = attr(attrs, "name").unwrap_or_default();
                // The relationship id's prefix is the writer's choice.
                let rid = attr(attrs, "r:id").or_else(|| {
                    attrs.split_whitespace().find_map(|a| {
                        a.split_once(":id=")
                            .map(|(_, v)| decode(v.trim_matches(['"', '\''])))
                    })
                });
                // A workbook's sheet list is rendered whole and outside the
                // text budget, so the count has its own cap.
                if sheets.len() >= MAX_SHEETS {
                    bail!("the workbook lists more than {MAX_SHEETS} sheets, which is not read");
                }
                let n = sheets.len() + 1;
                let path = rid
                    .and_then(|id| targets.get(&id).cloned())
                    .unwrap_or_else(|| format!("xl/worksheets/sheet{n}.xml"));
                sheets.push((name, path));
            }
            _ => {}
        }
    }
    if sheets.is_empty() {
        bail!("the workbook lists no sheets");
    }
    Ok((sheets, date1904))
}

fn read_xlsx(bytes: &[u8], shown: &str, spec: &str) -> Result<String> {
    let zip = Zip::open(bytes)?;
    let (sheets, date1904) = sheet_list(&zip)?;
    let total = sheets.len() as u32;
    let wanted = crate::document::parse_pages(spec, total).map_err(|e| {
        anyhow!(
            "{} (a workbook's pages are its sheets)",
            e.to_string().replace("page", "sheet")
        )
    })?;
    let strings = match zip.text("xl/sharedStrings.xml")? {
        Some(xml) => shared_strings(&xml)?,
        None => Vec::new(),
    };
    let dates = match zip.text("xl/styles.xml")? {
        Some(xml) => date_styles(&xml)?,
        None => Vec::new(),
    };
    let names: Vec<String> = sheets
        .iter()
        .enumerate()
        .map(|(i, (name, _))| format!("{} {:?}", i + 1, cell_text(name)))
        .collect();
    let mut budget = MAX_BOOK_BYTES;
    let mut rendered = 0usize;
    let mut out = format!(
        "workbook: {shown} · XLSX · {total} sheet(s): {}\n\
         Cells are tab-separated, one row per line; dates are ISO; a formula shows its last \
         saved value.\n",
        names.join(", ")
    );
    for n in wanted {
        let (name, path) = &sheets[n as usize - 1];
        // A read whose text budget is spent opens no further sheet: its
        // rows would be dropped anyway, and inflating it could exhaust the
        // archive's own budget and fail the sheets already read.
        if budget == 0 {
            out.push_str(&format!(
                "\n=== sheet {n} of {total} · {:?} · not read: this read's text budget was spent \
                 above. Ask for this sheet by its number with `pages` ===\n",
                cell_text(name)
            ));
            continue;
        }
        let xml = match zip.text(path) {
            Ok(Some(xml)) => xml,
            Ok(None) => {
                out.push_str(&format!(
                    "\n=== sheet {n} of {total} · {:?} · not a worksheet (a chart sheet, or its part is missing) ===\n",
                    cell_text(name)
                ));
                continue;
            }
            // The first sheet failing is the file's failure. A later one
            // keeps what was read and says which sheet was not.
            Err(e) if rendered == 0 => return Err(e),
            Err(_) => {
                out.push_str(&format!(
                    "\n=== sheet {n} of {total} · {:?} · could not be read in this pass (it may \
                     be damaged, or the sheets above used the {} MB one read inflates). Ask \
                     for this sheet alone with `pages` to see which ===\n",
                    cell_text(name),
                    MAX_TOTAL_BYTES >> 20
                ));
                continue;
            }
        };
        rendered += 1;
        let sheet = sheet_cells(&xml, &strings, &dates, date1904, &mut budget)?;
        let cols = sheet.rows.iter().map(Vec::len).max().unwrap_or(0);
        out.push_str(&format!(
            "\n=== sheet {n} of {total} · {:?} · {} row(s) × {cols} column(s) ===\n",
            cell_text(name),
            sheet.rows.len() + sheet.rows_dropped
        ));
        for row in &sheet.rows {
            out.push_str(&row.join("\t"));
            out.push('\n');
        }
        if sheet.budget_spent || (budget == 0 && sheet.rows_dropped > 0) {
            out.push_str(&format!(
                "[this read stops here: one read of a workbook is at most {MAX_BOOK_BYTES} bytes of \
                 text, and {} further row(s) of this sheet are not shown. Ask for one sheet at a \
                 time with `pages`]\n",
                sheet.rows_dropped
            ));
        } else if sheet.rows_dropped > 0 {
            out.push_str(&format!(
                "[{} more row(s) are in this sheet and not shown: only the first {MAX_ROWS} are read]\n",
                sheet.rows_dropped
            ));
        }
        if sheet.cols_dropped {
            out.push_str(&format!(
                "[cells past column {MAX_COLS} are in this sheet and not shown]\n"
            ));
        }
    }
    Ok(out)
}

// ── The Word file ───────────────────────────────────────────────────────

fn read_docx(bytes: &[u8], shown: &str) -> Result<String> {
    let zip = Zip::open(bytes)?;
    let xml = zip
        .text("word/document.xml")?
        .ok_or_else(|| anyhow!("the file has no word/document.xml"))?;
    let mut body = String::new();
    let mut chars = 0usize;
    let mut cut = false;
    let mut in_t = false;
    // Inside `w:tabs`, a paragraph's tab-stop declarations: each is a
    // `w:tab` too, and none of them is a tab in the text (review of #991).
    let mut in_stops = false;
    let mut push = |body: &mut String, s: &str| {
        for c in s.chars() {
            if chars >= MAX_DOC_CHARS {
                cut = true;
                return;
            }
            body.push(c);
            chars += 1;
        }
    };
    let mut x = Xml::new(&xml);
    while let Some(tok) = x.next()? {
        match tok {
            Tok::Open {
                name: "t",
                empty: false,
                ..
            } => in_t = true,
            Tok::Close("t") => in_t = false,
            Tok::Text(t) if in_t => push(&mut body, &decode(t)),
            Tok::Literal(t) if in_t => push(&mut body, t),
            Tok::Open {
                name: "tabs",
                empty: false,
                ..
            } => in_stops = true,
            Tok::Close("tabs") => in_stops = false,
            Tok::Open { name: "tab", .. } if !in_stops => push(&mut body, "\t"),
            Tok::Open {
                name: "br" | "cr", ..
            } => push(&mut body, "\n"),
            // A table cell ends in a tab and a row in a newline, so a table
            // reads as the rows it was; a cell's own paragraph adds none.
            Tok::Close("tc") => {
                while body.ends_with('\n') {
                    body.pop();
                }
                push(&mut body, "\t");
            }
            Tok::Close("tr") => {
                while body.ends_with('\t') {
                    body.pop();
                }
                push(&mut body, "\n");
            }
            Tok::Close("p") => push(&mut body, "\n"),
            _ => {}
        }
    }
    let mut out = format!(
        "document: {shown} · DOCX · its text, a paragraph per line (a table row is one line, \
         cells tab-separated). Headers, footers, footnotes, comments and tracked deletions \
         are not included.\n\n"
    );
    out.push_str(body.trim_end());
    out.push('\n');
    if cut {
        out.push_str(&format!(
            "[the document goes on: only its first {MAX_DOC_CHARS} characters are read]\n"
        ));
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// A zip of `(name, content)` entries, deflated, built by hand so the
    /// tests need no writer this crate does not otherwise have.
    pub(crate) fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut dir = Vec::new();
        for (name, content) in entries {
            let mut enc =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(content).unwrap();
            let data = enc.finish().unwrap();
            let offset = out.len() as u32;
            let head = |sig: &[u8; 4], central: bool| {
                let mut h = sig.to_vec();
                if central {
                    h.extend(20u16.to_le_bytes()); // version made by
                }
                h.extend(20u16.to_le_bytes()); // version needed
                h.extend(0u16.to_le_bytes()); // flags
                h.extend(8u16.to_le_bytes()); // deflate
                h.extend([0u8; 4]); // time, date
                h.extend(0u32.to_le_bytes()); // crc, which is not checked
                h.extend((data.len() as u32).to_le_bytes());
                h.extend((content.len() as u32).to_le_bytes());
                h.extend((name.len() as u16).to_le_bytes());
                h.extend(0u16.to_le_bytes()); // extra
                h
            };
            out.extend(head(b"PK\x03\x04", false));
            out.extend(name.as_bytes());
            out.extend(&data);
            dir.extend(head(b"PK\x01\x02", true));
            dir.extend([0u8; 10]); // comment len, disk, attrs
            dir.extend(offset.to_le_bytes());
            dir.extend(name.as_bytes());
        }
        let dir_at = out.len() as u32;
        out.extend(&dir);
        out.extend(b"PK\x05\x06");
        out.extend([0u8; 4]);
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((dir.len() as u32).to_le_bytes());
        out.extend(dir_at.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }

    const WORKBOOK: &str = r#"<?xml version="1.0"?><workbook xmlns:r="x"><sheets>
        <sheet name="Charges" sheetId="1" r:id="rId1"/>
        <sheet name="Notes &amp; totals" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
    const RELS: &str = r#"<Relationships>
        <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
        <Relationship Id="rId2" Target="/xl/worksheets/other.xml"/></Relationships>"#;
    const STRINGS: &str = r#"<sst><si><t>Merchant</t></si><si><t>Date</t></si><si><t>Amount</t></si>
        <si><r><t>Fern </t></r><r><t>&amp; Moss</t></r><rPh><t>guide</t></rPh></si></sst>"#;
    const STYLES: &str = r#"<styleSheet><numFmts><numFmt numFmtId="164" formatCode="yyyy\-mm\-dd"/>
        <numFmt numFmtId="165" formatCode="0.00 &quot;days&quot;"/></numFmts>
        <cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/><xf numFmtId="165"/></cellXfs></styleSheet>"#;
    const SHEET1: &str = r#"<worksheet><sheetData>
        <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c></row>
        <row r="2"><c r="A2" t="s"><v>3</v></c><c r="B2" s="1"><v>46204</v></c><c r="C2"><v>174.73</v></c></row>
        <row r="4"><c r="A4" t="inlineStr"><is><t>a	b</t></is></c><c r="C4" s="3"><f>1+1</f><v>2</v></c><c r="D4" t="b"><v>1</v></c></row>
        </sheetData></worksheet>"#;
    const SHEET2: &str =
        r#"<worksheet><sheetData><row><c s="2"><v>46204.5</v></c></row></sheetData></worksheet>"#;

    fn workbook() -> Vec<u8> {
        zip_of(&[
            ("xl/workbook.xml", WORKBOOK.as_bytes()),
            ("xl/_rels/workbook.xml.rels", RELS.as_bytes()),
            ("xl/sharedStrings.xml", STRINGS.as_bytes()),
            ("xl/styles.xml", STYLES.as_bytes()),
            ("xl/worksheets/sheet1.xml", SHEET1.as_bytes()),
            ("xl/worksheets/other.xml", SHEET2.as_bytes()),
        ])
    }

    /// The case that started this: a sheet of charges, read as rows a
    /// program can split, with the date a date and not serial 46204.
    #[test]
    fn a_workbook_reads_as_rows_with_dates_as_dates() {
        let out = read(&workbook(), "charges.xlsx", "all").unwrap();
        assert!(
            out.contains(r#"2 sheet(s): 1 "Charges", 2 "Notes & totals""#),
            "{out}"
        );
        assert!(out.contains("Merchant\tDate\tAmount\n"), "{out}");
        // A rich string is its runs; the phonetic guide is not text.
        assert!(out.contains("Fern & Moss\t2026-07-01\t174.73\n"), "{out}");
        // Row 3 is absent from the file and is a blank line, so line n is
        // row n; a tab inside a cell does not make a column; a formula
        // shows its value; a number format with quoted "days" is no date.
        assert!(out.contains("174.73\n\na b\t\t2\tTRUE\n"), "{out}");
        assert!(out.contains("4 row(s) × 4 column(s)"), "{out}");
        // A custom date format, a time of day, and a cell with no `r`.
        assert!(out.contains("2026-07-01 12:00:00"), "{out}");
    }

    #[test]
    fn sheets_are_chosen_like_pages() {
        let out = read(&workbook(), "w.xlsx", "2").unwrap();
        assert!(
            out.contains("=== sheet 2 of 2") && !out.contains("=== sheet 1 of 2"),
            "{out}"
        );
        let err = read(&workbook(), "w.xlsx", "3").unwrap_err().to_string();
        assert!(err.contains("sheet 3 is past the end"), "{err}");
    }

    #[test]
    fn a_word_file_reads_as_paragraphs_and_table_rows() {
        let doc = r#"<w:document><w:body>
            <w:p><w:r><w:t>Dear Ines,</w:t></w:r></w:p>
            <w:p><w:r><w:t xml:space="preserve">Two </w:t></w:r><w:r><w:t>runs &lt;here&gt;</w:t><w:delText>gone</w:delText></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            </w:body></w:document>"#;
        let out = read(
            &zip_of(&[("word/document.xml", doc.as_bytes())]),
            "l.docx",
            "1-5",
        )
        .unwrap();
        assert!(out.contains("Dear Ines,\nTwo runs <here>\na\tb\n"), "{out}");
        assert!(!out.contains("gone"), "{out}");
    }

    /// The bytes decide, and what is not read is refused by name.
    #[test]
    fn other_zips_are_refused_by_what_they_are() {
        let ppt = zip_of(&[("ppt/presentation.xml", b"<p/>")]);
        assert!(kind_of(&ppt)
            .unwrap_err()
            .to_string()
            .contains("PowerPoint"));
        let plain = zip_of(&[("notes.txt", b"hello")]);
        assert!(kind_of(&plain).unwrap_err().to_string().contains("neither"));
        assert!(kind_of(b"PK\x03\x04 and then nothing").is_err());
        assert!(!looks_like_zip(b"%PDF-1.7"));
    }

    /// A file cannot define an entity, so it cannot define one that
    /// expands; and an unknown reference is left as written.
    #[test]
    fn a_document_type_is_refused_and_entities_are_the_fixed_set() {
        let bomb = r#"<!DOCTYPE x [<!ENTITY a "aaaa">]><sst><si><t>&a;</t></si></sst>"#;
        assert!(shared_strings(bomb)
            .unwrap_err()
            .to_string()
            .contains("document type"));
        assert_eq!(
            decode("a &amp; b &#65;&#x42; &nope; &"),
            "a & b AB &nope; &"
        );
    }

    /// The declared sizes are not believed: an entry is inflated through a
    /// bound, and one that passes it stops the read.
    #[test]
    fn an_entry_that_inflates_past_the_cap_is_refused() {
        let big = vec![b'a'; 1024 * 1024];
        let zip_bytes = zip_of(&[("xl/workbook.xml", &big)]);
        // Three hundred kilobytes of zip would be far more than this; the
        // point is the mechanism, so the budget is what is shrunk.
        let zip = Zip::open(&zip_bytes).unwrap();
        zip.budget.set(1000);
        let err = zip.text("xl/workbook.xml").unwrap_err().to_string();
        assert!(err.contains("inflates past"), "{err}");
        // Within budget it reads, and the budget is spent.
        zip.budget.set(2 * 1024 * 1024);
        assert_eq!(
            zip.text("xl/workbook.xml").unwrap().unwrap().len(),
            big.len()
        );
        assert_eq!(zip.budget.get(), 1024 * 1024);
    }

    /// A cap that bit is said: a truncated sheet must not read as whole.
    #[test]
    fn rows_past_the_cap_are_counted_out_loud() {
        let mut sheet = String::from("<worksheet><sheetData>");
        for i in 1..=MAX_ROWS + 7 {
            sheet.push_str(&format!(r#"<row r="{i}"><c r="A{i}"><v>{i}</v></c></row>"#));
        }
        sheet.push_str("</sheetData></worksheet>");
        let s = sheet_cells(&sheet, &[], &[], false, &mut { usize::MAX }).unwrap();
        assert_eq!((s.rows.len(), s.rows_dropped), (MAX_ROWS, 7));
        // And a row number in the millions does not allocate its blanks.
        let far = r#"<worksheet><sheetData><row r="1048576"><c><v>1</v></c></row></sheetData></worksheet>"#;
        let s = sheet_cells(far, &[], &[], false, &mut { usize::MAX }).unwrap();
        assert_eq!((s.rows.len(), s.rows_dropped), (MAX_ROWS, 1));
    }

    /// The caps on rows, columns and cells multiply to gigabytes; the
    /// workbook's own budget is what bounds a read. A sheet of wide, long
    /// cells stops at the budget and says how many rows it left out.
    #[test]
    fn a_workbook_of_long_cells_stops_at_its_text_budget() {
        let cell = "x".repeat(MAX_CELL_CHARS);
        let mut xml = String::from("<worksheet><sheetData>");
        for r in 1..=40 {
            xml.push_str(&format!("<row r=\"{r}\">"));
            for _ in 0..50 {
                xml.push_str(&format!("<c t=\"str\"><v>{cell}</v></c>"));
            }
            xml.push_str("</row>");
        }
        xml.push_str("</sheetData></worksheet>");
        let mut budget = MAX_BOOK_BYTES;
        let s = sheet_cells(&xml, &[], &[], false, &mut budget).unwrap();
        let kept: usize = s.rows.iter().flatten().map(String::len).sum();
        assert!(kept <= MAX_BOOK_BYTES, "{kept}");
        assert!(s.budget_spent && budget == 0);
        assert_eq!(s.rows.len() + s.rows_dropped, 40);
        assert!(s.rows_dropped >= 29, "{}", s.rows_dropped);
        // The next sheet of the same read gets nothing.
        let next = sheet_cells(&xml, &[], &[], false, &mut budget).unwrap();
        assert!(next.rows.is_empty() && next.rows_dropped == 40);
    }

    /// A run of bare ampersands is decoded in one pass: each looks a few
    /// bytes ahead for its `;`, never to the end of the text.
    #[test]
    fn a_run_of_ampersands_decodes_in_linear_time() {
        let run = "&".repeat(2_000_000);
        let started = std::time::Instant::now();
        assert_eq!(decode(&run).len(), run.len());
        // Quadratic was 2 * 10^12 byte comparisons here: minutes, not this.
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(
            decode("a &amp; b &#x41;&#66; &nosuchentityname; &"),
            "a & b AB &nosuchentityname; &"
        );
    }

    #[test]
    fn a_workbook_listing_too_many_sheets_is_refused() {
        let mut book = String::from("<workbook><sheets>");
        for i in 0..=MAX_SHEETS {
            book.push_str(&format!("<sheet name=\"s{i}\" sheetId=\"{i}\"/>"));
        }
        book.push_str("</sheets></workbook>");
        let zip = zip_of(&[("xl/workbook.xml", book.as_bytes())]);
        let err = read(&zip, "big.xlsx", "").unwrap_err();
        assert!(format!("{err:#}").contains("more than"), "{err:#}");
    }

    /// A paragraph's declared tab stops are formatting. Only a `w:tab` in a
    /// run is a tab in the text, so a table row keeps its columns.
    #[test]
    fn a_tab_stop_declaration_is_not_a_tab() {
        let doc = "<w:document><w:body><w:p><w:pPr><w:tabs><w:tab w:val=\"left\" w:pos=\"720\"/>\
                   <w:tab w:val=\"right\" w:pos=\"9000\"/></w:tabs></w:pPr>\
                   <w:r><w:t>Total</w:t><w:tab/><w:t>12</w:t></w:r></w:p></w:body></w:document>";
        let zip = zip_of(&[("word/document.xml", doc.as_bytes())]);
        let out = read(&zip, "a.docx", "").unwrap();
        assert!(out.contains("\nTotal\t12\n"), "{out:?}");
    }

    /// A read that has spent its text budget opens no further sheet, and
    /// says which sheets it did not read instead of failing the whole file.
    #[test]
    fn sheets_past_a_spent_budget_are_named_not_read() {
        let cell = "x".repeat(MAX_CELL_CHARS);
        let mut big = String::from("<worksheet><sheetData>");
        for r in 1..=12 {
            big.push_str(&format!("<row r=\"{r}\">"));
            for _ in 0..50 {
                big.push_str(&format!("<c t=\"str\"><v>{cell}</v></c>"));
            }
            big.push_str("</row>");
        }
        big.push_str("</sheetData></worksheet>");
        let book = "<workbook><sheets><sheet name=\"A\" sheetId=\"1\"/>\
                    <sheet name=\"B\" sheetId=\"2\"/></sheets></workbook>";
        let zip = zip_of(&[
            ("xl/workbook.xml", book.as_bytes()),
            ("xl/worksheets/sheet1.xml", big.as_bytes()),
            ("xl/worksheets/sheet2.xml", big.as_bytes()),
        ]);
        let out = read(&zip, "two.xlsx", "").unwrap();
        let end = &out[out.len() - 400..];
        assert!(out.contains("this read stops here"), "{end}");
        assert!(out.contains("sheet 2 of 2 · \"B\" · not read"), "{end}");
        // Asked for alone, the second sheet is read.
        let second = read(&zip, "two.xlsx", "2").unwrap();
        assert!(
            second.contains("sheet 2 of 2 · \"B\" · 12 row(s)"),
            "{}",
            &second[..300]
        );
    }

    /// One very long shared string behind every cell of a full sheet: the
    /// string is cut to a cell once, and cells past a cap are not rendered,
    /// so the read is fast. Rendering each first took tens of seconds from
    /// a file of a few kilobytes.
    #[test]
    fn a_long_shared_string_behind_many_cells_is_read_quickly() {
        let strings = shared_strings(&format!(
            "<sst><si><t>{}</t></si></sst>",
            "y".repeat(4_000_000)
        ))
        .unwrap();
        assert!(strings[0].len() <= MAX_CELL_CHARS + 4);
        let mut xml = String::from("<worksheet><sheetData>");
        for r in 1..=MAX_ROWS + 500 {
            xml.push_str(&format!("<row r=\"{r}\">"));
            for _ in 0..40 {
                xml.push_str("<c t=\"s\"><v>0</v></c>");
            }
            xml.push_str("</row>");
        }
        xml.push_str("</sheetData></worksheet>");
        let started = std::time::Instant::now();
        let mut budget = MAX_BOOK_BYTES;
        let s = sheet_cells(&xml, &strings, &[], false, &mut budget).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(s.budget_spent);
        assert_eq!(s.rows.len() + s.rows_dropped, MAX_ROWS + 500);
    }

    /// The cap on shared strings holds for both spellings of an entry.
    #[test]
    fn shared_strings_are_counted_in_either_form() {
        for one in ["<si/>", "<si></si>"] {
            let xml = format!("<sst>{}</sst>", one.repeat(MAX_SHARED_STRINGS + 1));
            assert!(shared_strings(&xml).is_err(), "{one}");
        }
        assert_eq!(
            shared_strings("<sst><si/><si><t>a</t></si></sst>").unwrap(),
            ["", "a"]
        );
    }

    #[test]
    fn serials_follow_the_1900_and_1904_calendars() {
        assert_eq!(serial_to_iso(1.0, false).as_deref(), Some("1900-01-01"));
        assert_eq!(serial_to_iso(61.0, false).as_deref(), Some("1900-03-01"));
        assert_eq!(serial_to_iso(46204.0, false).as_deref(), Some("2026-07-01"));
        assert_eq!(serial_to_iso(0.25, false).as_deref(), Some("06:00:00"));
        assert_eq!(serial_to_iso(1.0, true).as_deref(), Some("1904-01-02"));
        assert_eq!(serial_to_iso(-3.0, false), None);
        assert!(is_date_format(14, None) && is_date_format(164, Some("mmm d, yyyy")));
        assert!(!is_date_format(0, None) && !is_date_format(165, Some("0.00 \"days\"")));
        assert!(!is_date_format(166, Some("[Red]0.00")));
        assert_eq!(
            (column_of("A1"), column_of("AB12"), column_of("7")),
            (Some(0), Some(27), None)
        );
    }
}
