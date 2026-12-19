//! Calibre's own per-book metadata document (`metadata.opf`, OPF 2.0).
//!
//! Calibre writes one of these beside a book's formats (`calibredb
//! backup_metadata`) and reads one back, so it is the format another Calibre
//! and the wider ebook ecosystem already speak: `dc:title`, `dc:creator`,
//! `dc:subject`, `dc:publisher`, `dc:identifier opf:scheme=…`,
//! `dc:description`, `dc:date`, and the `calibre:*` metas for series and
//! sorting. This module writes the same shape Calibre 9.20 writes
//! (`fixtures/calibre-9.20-metadata.opf`) and reads it back.
//!
//! Nothing here writes a `metadata.opf` into a book folder: Calibre owns that
//! backup (see ROADMAP §6, "metadata_dirtied instead of writing metadata.opf").
//! The export target is a directory the caller names; the import reads one.

use crate::{
    parse_calibre_time, update_book_metadata, BookEdit, BookMetadata, CalibreError,
    MetadataIdentifier, Result,
};
use lorebook_core::Book;
use roxmltree::{Document, Node};
use rusqlite::{params, Connection};
use std::time::{Duration, SystemTime};

const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const OPF_NS: &str = "http://www.idpf.org/2007/opf";

/// One book as a Calibre `metadata.opf` carries it.
///
/// `edit` is the part [`update_book_metadata`] can write; the other fields are
/// the columns a `BookEdit` does not carry (sorting, the two timestamps) and
/// the two identifiers that name the book rather than describe it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpfBook {
    /// `<dc:identifier opf:scheme="calibre">` — Calibre's own row id.
    pub calibre_id: Option<i64>,
    /// `<dc:identifier opf:scheme="uuid">` — the stable identity across
    /// libraries, and what an import matches on.
    pub uuid: Option<String>,
    /// `<meta name="calibre:title_sort">` — Calibre's `books.sort`.
    pub title_sort: Option<String>,
    /// `opf:file-as` on the first creator — Calibre's `books.author_sort`.
    pub author_sort: Option<String>,
    /// `<meta name="calibre:timestamp">` in Calibre's column form.
    pub timestamp: Option<String>,
    /// `<dc:date>` in Calibre's column form; the `0101-01-01` sentinel reads
    /// as `None`, because Calibre means "no date" by it.
    pub pubdate: Option<String>,
    /// Title, authors, series, tags, publisher, languages, identifiers,
    /// comments. `None` on a field the document did not name, so applying it
    /// leaves the column alone.
    pub edit: BookEdit,
}

/// Render a book and its extended metadata as Calibre's `metadata.opf`.
pub fn to_opf(book: &Book, metadata: &BookMetadata) -> String {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='utf-8'?>\n");
    out.push_str(
        "<package xmlns=\"http://www.idpf.org/2007/opf\" unique-identifier=\"uuid_id\" version=\"2.0\">\n",
    );
    out.push_str(
        "    <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:opf=\"http://www.idpf.org/2007/opf\">\n",
    );
    out.push_str(&format!(
        "        <dc:identifier opf:scheme=\"calibre\" id=\"calibre_id\">{}</dc:identifier>\n",
        book.id
    ));
    if let Some(uuid) = book
        .uuid
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        out.push_str(&format!(
            "        <dc:identifier opf:scheme=\"uuid\" id=\"uuid_id\">{}</dc:identifier>\n",
            escape_text(uuid)
        ));
    }
    out.push_str(&format!(
        "        <dc:title>{}</dc:title>\n",
        escape_text(&book.title)
    ));
    for author in &book.authors {
        match book
            .author_sort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(sort) => out.push_str(&format!(
                "        <dc:creator opf:file-as=\"{}\" opf:role=\"aut\">{}</dc:creator>\n",
                escape_attr(sort),
                escape_text(author)
            )),
            None => out.push_str(&format!(
                "        <dc:creator opf:role=\"aut\">{}</dc:creator>\n",
                escape_text(author)
            )),
        }
    }
    if let Some(iso) = book.pubdate.and_then(format_iso) {
        out.push_str(&format!("        <dc:date>{iso}</dc:date>\n"));
    }
    if let Some(comments) = metadata
        .comments
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        out.push_str(&format!(
            "        <dc:description>{}</dc:description>\n",
            escape_text(comments)
        ));
    }
    if let Some(publisher) = metadata
        .publisher
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        out.push_str(&format!(
            "        <dc:publisher>{}</dc:publisher>\n",
            escape_text(publisher)
        ));
    }
    for identifier in &metadata.identifiers {
        out.push_str(&format!(
            "        <dc:identifier opf:scheme=\"{}\">{}</dc:identifier>\n",
            escape_attr(&identifier.scheme.to_uppercase()),
            escape_text(&identifier.value)
        ));
    }
    for language in &metadata.languages {
        out.push_str(&format!(
            "        <dc:language>{}</dc:language>\n",
            escape_text(language)
        ));
    }
    for tag in &book.tags {
        out.push_str(&format!(
            "        <dc:subject>{}</dc:subject>\n",
            escape_text(tag)
        ));
    }
    let series = book
        .series
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(series) = series {
        out.push_str(&format!(
            "        <meta name=\"calibre:series\" content=\"{}\"/>\n",
            escape_attr(series)
        ));
    }
    if series.is_some() || book.series_index != 1.0 {
        out.push_str(&format!(
            "        <meta name=\"calibre:series_index\" content=\"{}\"/>\n",
            number(book.series_index)
        ));
    }
    if let Some(iso) = book.timestamp.and_then(format_iso) {
        out.push_str(&format!(
            "        <meta name=\"calibre:timestamp\" content=\"{iso}\"/>\n"
        ));
    }
    if let Some(sort) = book
        .sort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!(
            "        <meta name=\"calibre:title_sort\" content=\"{}\"/>\n",
            escape_attr(sort)
        ));
    }
    out.push_str("    </metadata>\n");
    if book.has_cover {
        out.push_str("    <guide>\n");
        out.push_str("        <reference type=\"cover\" title=\"Cover\" href=\"cover.jpg\"/>\n");
        out.push_str("    </guide>\n");
    }
    out.push_str("</package>\n");
    out
}

/// Parse a Calibre `metadata.opf` (or any OPF 2.0/3.0 document that carries
/// Dublin Core metadata in the shape Calibre writes).
pub fn from_opf(xml: &str) -> Result<OpfBook> {
    let doc = Document::parse(xml)
        .map_err(|e| CalibreError::Invalid(format!("metadata.opf is not XML: {e}")))?;
    let root = doc.root_element();
    let metadata_node = root
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "metadata")
        .ok_or_else(|| CalibreError::Invalid("metadata.opf has no <metadata> element".into()))?;

    let mut out = OpfBook::default();
    let mut title: Option<String> = None;
    let mut authors: Vec<String> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    let mut languages: Vec<String> = Vec::new();
    let mut identifiers: Vec<MetadataIdentifier> = Vec::new();
    let mut publisher: Option<String> = None;
    let mut comments: Option<String> = None;
    let mut series: Option<String> = None;
    let mut series_index: Option<f64> = None;

    for node in metadata_node.children().filter(Node::is_element) {
        let name = node.tag_name().name();
        let namespace = node.tag_name().namespace();
        let text = node.text().unwrap_or("").trim().to_string();
        if namespace == Some(DC_NS) {
            match name {
                "title" if title.is_none() && !text.is_empty() => title = Some(text),
                "creator" => {
                    if !text.is_empty() {
                        authors.push(text);
                    }
                    if out.author_sort.is_none() {
                        out.author_sort = attr(node, OPF_NS, "file-as")
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                            .map(str::to_string);
                    }
                }
                "subject" => {
                    if !text.is_empty() {
                        tags.push(text);
                    }
                }
                "language" => {
                    if !text.is_empty() {
                        languages.push(text);
                    }
                }
                "publisher" if publisher.is_none() && !text.is_empty() => publisher = Some(text),
                "description" => {
                    if !text.is_empty() {
                        comments = Some(text);
                    }
                }
                "date" => out.pubdate = to_calibre_time(&text),
                "identifier" => {
                    let scheme = attr(node, OPF_NS, "scheme").unwrap_or("").trim();
                    if scheme.eq_ignore_ascii_case("calibre") {
                        out.calibre_id = text.parse::<i64>().ok();
                    } else if scheme.eq_ignore_ascii_case("uuid") {
                        if !text.is_empty() {
                            out.uuid = Some(text);
                        }
                    } else if !scheme.is_empty() && !text.is_empty() {
                        identifiers.push(MetadataIdentifier {
                            scheme: scheme.to_lowercase(),
                            value: text,
                        });
                    }
                }
                _ => {}
            }
        } else if name == "meta" {
            let key = node.attribute("name").unwrap_or("");
            let content = node.attribute("content").unwrap_or("").trim();
            match key {
                "calibre:series" if !content.is_empty() => series = Some(content.to_string()),
                "calibre:series_index" => series_index = content.parse::<f64>().ok(),
                "calibre:title_sort" if !content.is_empty() => {
                    out.title_sort = Some(content.to_string())
                }
                "calibre:timestamp" => out.timestamp = to_calibre_time(content),
                _ => {}
            }
        }
    }

    out.edit = BookEdit {
        title,
        authors: if authors.is_empty() {
            None
        } else {
            Some(authors)
        },
        series,
        series_index,
        tags: if tags.is_empty() { None } else { Some(tags) },
        publisher,
        languages: if languages.is_empty() {
            None
        } else {
            Some(languages)
        },
        identifiers: if identifiers.is_empty() {
            None
        } else {
            Some(identifiers)
        },
        comments,
        expected_modified: None,
    };
    Ok(out)
}

/// Apply a parsed `metadata.opf` to one book: the editable fields through
/// [`update_book_metadata`] (one transaction), then the columns a `BookEdit`
/// does not carry.
pub fn apply_opf(conn: &Connection, id: i64, doc: &OpfBook) -> Result<BookMetadata> {
    let metadata = update_book_metadata(conn, id, &doc.edit)?;
    for (column, value) in [
        ("sort", doc.title_sort.as_deref()),
        ("author_sort", doc.author_sort.as_deref()),
        ("timestamp", doc.timestamp.as_deref()),
        ("pubdate", doc.pubdate.as_deref()),
    ] {
        if let Some(value) = value {
            conn.execute(
                &format!("UPDATE books SET {column} = ?2 WHERE id = ?1"),
                params![id, value],
            )
            .map_err(|e| CalibreError::Sql(format!("update {column}: {e}")))?;
        }
    }
    Ok(metadata)
}

/// The library row a `metadata.opf` names, by its Calibre uuid.
pub fn find_by_uuid(conn: &Connection, uuid: &str) -> Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    conn.query_row("SELECT id FROM books WHERE uuid = ?1", params![uuid], |r| {
        r.get::<_, i64>(0)
    })
    .optional()
    .map_err(|e| CalibreError::Sql(format!("find book by uuid {uuid}: {e}")))
}

fn attr<'a>(node: Node<'a, 'a>, namespace: &str, name: &str) -> Option<&'a str> {
    node.attribute((namespace, name))
        .or_else(|| node.attribute(name))
}

fn number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_attr(text: &str) -> String {
    escape_text(text).replace('"', "&quot;")
}

/// `SystemTime` → `YYYY-MM-DDTHH:MM:SS+00:00`, the form Calibre writes in an
/// OPF. `None` for a time before the epoch (the `0101-01-01` sentinel).
fn format_iso(time: SystemTime) -> Option<String> {
    let secs = time.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    let days = (secs / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    let rem = secs % 86_400;
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    ))
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 → (year, month, day).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// An OPF date → the text Calibre stores in `books.pubdate` /
/// `books.timestamp` (`YYYY-MM-DD HH:MM:SS+00:00`, UTC). Non-UTC offsets are
/// converted; the `0101-01-01` sentinel reads as `None`.
fn to_calibre_time(iso: &str) -> Option<String> {
    let iso = iso.trim();
    if iso.is_empty() {
        return None;
    }
    let (date, rest) = match iso.split_once('T') {
        Some(parts) => parts,
        None => match iso.split_once(' ') {
            Some(parts) => parts,
            None => (iso, "00:00:00"),
        },
    };
    let mut date_parts = date.split('-');
    let year = date_parts.next()?;
    let month = date_parts.next()?;
    let day = date_parts.next()?;
    if year == "0101" {
        return None;
    }
    // Time, then an optional offset (+HH:MM, -HH:MM or Z).
    let rest = rest.trim_end_matches('Z');
    let (time, offset_minutes) = match rest.find(['+', '-']) {
        Some(at) => {
            let (time, offset) = rest.split_at(at);
            let sign = if offset.starts_with('-') { -1 } else { 1 };
            let mut pieces = offset[1..].split(':');
            let hours: i64 = pieces.next().unwrap_or("0").parse().unwrap_or(0);
            let minutes: i64 = pieces.next().unwrap_or("0").parse().unwrap_or(0);
            (time, sign * (hours * 60 + minutes))
        }
        None => (rest, 0),
    };
    let local = format!("{year}-{month}-{day} {time}");
    let time = parse_calibre_time(Some(&local))?;
    let utc = if offset_minutes >= 0 {
        time - Duration::from_secs((offset_minutes * 60) as u64)
    } else {
        time + Duration::from_secs((-offset_minutes * 60) as u64)
    };
    Some(format_iso(utc)?.replacen('T', " ", 1))
}
