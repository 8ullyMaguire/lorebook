//! Embedded metadata and cover extraction.
//!
//! The rule is **the file is the first source**: a scan parses the filename
//! only as a fallback. This crate reads what the file itself says and returns
//! it without touching the library. It never writes to the book file.
//!
//! Formats are detected by content first. TXT has no magic bytes, so its
//! extension is the only signal; that limitation is stated in [`Capability`]
//! rather than hidden.
//!
//! PDF extraction shells out to poppler (`pdfinfo`, `pdftoppm`). A missing tool
//! is a warning, not a failed scan: a library with PDFs must remain usable on a
//! machine without poppler.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use roxmltree::{Document, Node};
use thiserror::Error;
use zip::ZipArchive;

/// The formats this crate knows how to name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Epub,
    Mobi,
    Azw3,
    Pdf,
    Txt,
    Cbz,
    Cbr,
    Djvu,
    Unknown,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Epub => "epub",
            Format::Mobi => "mobi",
            Format::Azw3 => "azw3",
            Format::Pdf => "pdf",
            Format::Txt => "txt",
            Format::Cbz => "cbz",
            Format::Cbr => "cbr",
            Format::Djvu => "djvu",
            Format::Unknown => "unknown",
        }
    }
}

/// What Lorebook can do with a format today.
///
/// `metadata` means embedded metadata is read, not guessed from a filename.
/// `cover` means an actual image is extracted. `read` is the in-app reader;
/// `write` is a metadata write back into the file. CBR and DJVU are scan-only
/// until a reader lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    pub format: Format,
    pub metadata: bool,
    pub cover: bool,
    pub read: bool,
    pub write: bool,
}

/// The single source of truth for the format matrix.
pub const CAPABILITIES: [Capability; 8] = [
    Capability {
        format: Format::Epub,
        metadata: true,
        cover: true,
        read: true,
        write: true,
    },
    Capability {
        format: Format::Mobi,
        metadata: true,
        cover: true,
        read: true,
        write: false,
    },
    Capability {
        format: Format::Azw3,
        metadata: true,
        cover: true,
        read: true,
        write: false,
    },
    Capability {
        format: Format::Pdf,
        metadata: true,
        cover: true,
        read: true,
        write: false,
    },
    Capability {
        format: Format::Txt,
        metadata: false,
        cover: false,
        read: true,
        write: true,
    },
    Capability {
        format: Format::Cbz,
        metadata: true,
        cover: true,
        read: true,
        write: true,
    },
    Capability {
        format: Format::Cbr,
        metadata: false,
        cover: false,
        read: false,
        write: false,
    },
    Capability {
        format: Format::Djvu,
        metadata: false,
        cover: false,
        read: false,
        write: false,
    },
];

pub fn capability(format: Format) -> Capability {
    CAPABILITIES
        .iter()
        .copied()
        .find(|c| c.format == format)
        .unwrap_or(Capability {
            format,
            metadata: false,
            cover: false,
            read: false,
            write: false,
        })
}

/// A cover image exactly as it was embedded in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    pub bytes: Vec<u8>,
    /// `jpg`, `png`, `gif` or `webp`; suitable as a file extension.
    pub extension: &'static str,
}

/// Metadata read from inside a file. Every field is optional because a real
/// file is allowed to be incomplete; the caller decides the fallback.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtractedMetadata {
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub tags: Vec<String>,
    pub language: Option<String>,
    pub publisher: Option<String>,
    pub description: Option<String>,
    /// `(scheme, value)`, scheme lower-case, e.g. `("isbn", "978…")`.
    pub identifiers: Vec<(String, String)>,
    pub cover: Option<Cover>,
}

/// What extraction found, plus anything that could not be read.
#[derive(Debug, Clone, PartialEq)]
pub struct Extraction {
    pub format: Format,
    pub metadata: ExtractedMetadata,
    pub warnings: Vec<String>,
}

/// One spine document of an EPUB, in reading order.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Chapter {
    pub index: usize,
    pub href: String,
    /// The document's `<title>`/first heading, or "Chapter N".
    pub title: String,
    pub html: String,
}

#[derive(Debug, Error)]
pub enum ExtractError {
    #[error("cannot read {path}: {message}")]
    Io { path: PathBuf, message: String },
    #[error("not a valid ZIP container: {0}")]
    Zip(String),
    #[error("invalid XML: {0}")]
    Xml(String),
    #[error("no EPUB container rootfile")]
    NoContainer,
    #[error("format {0:?} has no reader yet")]
    Unsupported(Format),
}

/// Detect a format by magic bytes, using the extension only where the bytes
/// cannot decide (TXT) or to split a shared container (MOBI vs AZW3).
pub fn sniff(path: &Path) -> Result<Format, ExtractError> {
    let mut file = File::open(path).map_err(|e| io_error(path, e))?;
    let mut head = [0u8; 80];
    let n = file.read(&mut head).map_err(|e| io_error(path, e))?;
    let head = &head[..n];
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default();

    if head.starts_with(b"%PDF-") {
        return Ok(Format::Pdf);
    }
    if head.starts_with(b"Rar!\x1a\x07") {
        return Ok(Format::Cbr);
    }
    if head.starts_with(b"AT&TFORM") && head.get(12..16) == Some(b"DJVU") {
        return Ok(Format::Djvu);
    }
    if head.get(60..68) == Some(b"BOOKMOBI") {
        return Ok(if ext == "azw3" {
            Format::Azw3
        } else {
            Format::Mobi
        });
    }
    if head.starts_with(b"PK\x03\x04") {
        if ext == "cbz" {
            return Ok(Format::Cbz);
        }
        if ext == "epub" {
            return Ok(Format::Epub);
        }
        return sniff_zip(path);
    }
    if ext == "txt" {
        return Ok(Format::Txt);
    }
    if ext == "mobi" {
        return Ok(Format::Mobi);
    }
    if ext == "azw3" {
        return Ok(Format::Azw3);
    }
    Ok(Format::Unknown)
}

fn sniff_zip(path: &Path) -> Result<Format, ExtractError> {
    let file = File::open(path).map_err(|e| io_error(path, e))?;
    let mut zip = ZipArchive::new(file).map_err(|e| ExtractError::Zip(e.to_string()))?;
    if let Ok(mut entry) = zip.by_name("mimetype") {
        let mut kind = Vec::new();
        entry
            .read_to_end(&mut kind)
            .map_err(|e| ExtractError::Zip(e.to_string()))?;
        if kind == b"application/epub+zip" {
            return Ok(Format::Epub);
        }
    }
    let mut has_comic_info = false;
    let mut has_image = false;
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index(i) else {
            continue;
        };
        let name = entry.name().to_ascii_lowercase();
        if name.ends_with("comicinfo.xml") {
            has_comic_info = true;
        }
        if [".jpg", ".jpeg", ".png", ".gif", ".webp"]
            .iter()
            .any(|ext| name.ends_with(ext))
        {
            has_image = true;
        }
    }
    if has_comic_info || has_image {
        Ok(Format::Cbz)
    } else {
        Ok(Format::Unknown)
    }
}

/// Read embedded metadata and a cover from `path`.
pub fn extract(path: &Path) -> Result<Extraction, ExtractError> {
    let format = sniff(path)?;
    match format {
        Format::Epub => extract_epub(path),
        Format::Cbz => extract_cbz(path),
        Format::Mobi | Format::Azw3 => extract_mobi(path, format),
        Format::Pdf => Ok(extract_pdf(path)),
        Format::Txt => Ok(Extraction {
            format,
            metadata: ExtractedMetadata::default(),
            warnings: vec![
                "TXT has no embedded metadata; the filename fallback supplies the title".into(),
            ],
        }),
        Format::Cbr | Format::Djvu | Format::Unknown => Err(ExtractError::Unsupported(format)),
    }
}

// ---------------------------------------------------------------------------
// EPUB
// ---------------------------------------------------------------------------

/// Count the pages a format exposes without converting it.
///
/// EPUB counts spine items; CBZ counts page images; PDF asks poppler. A format
/// whose pagination cannot be counted is `Unsupported` rather than a guess.
pub fn page_count(path: &Path) -> Result<u32, ExtractError> {
    match sniff(path)? {
        Format::Epub => {
            let file = File::open(path).map_err(|e| io_error(path, e))?;
            let mut zip = ZipArchive::new(file).map_err(|e| ExtractError::Zip(e.to_string()))?;
            let container = read_zip_text(&mut zip, "META-INF/container.xml")?;
            let container_doc =
                Document::parse(&container).map_err(|e| ExtractError::Xml(e.to_string()))?;
            let opf_path = container_doc
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "rootfile")
                .and_then(|n| n.attribute("full-path"))
                .ok_or(ExtractError::NoContainer)?;
            let opf = read_zip_text(&mut zip, opf_path)?;
            let opf_doc = Document::parse(&opf).map_err(|e| ExtractError::Xml(e.to_string()))?;
            let pages = opf_doc
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "itemref")
                .count();
            Ok(pages as u32)
        }
        Format::Cbz => {
            let file = File::open(path).map_err(|e| io_error(path, e))?;
            let mut zip = ZipArchive::new(file).map_err(|e| ExtractError::Zip(e.to_string()))?;
            let mut pages = 0;
            for index in 0..zip.len() {
                let entry = zip
                    .by_index(index)
                    .map_err(|e| ExtractError::Zip(e.to_string()))?;
                if entry.is_dir() {
                    continue;
                }
                let name = entry.name().to_ascii_lowercase();
                if [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"]
                    .iter()
                    .any(|extension| name.ends_with(extension))
                {
                    pages += 1;
                }
            }
            Ok(pages)
        }
        Format::Pdf => {
            let output =
                Command::new("pdfinfo")
                    .arg(path)
                    .output()
                    .map_err(|e| ExtractError::Io {
                        path: path.to_path_buf(),
                        message: format!("pdfinfo: {e}"),
                    })?;
            if !output.status.success() {
                return Err(ExtractError::Io {
                    path: path.to_path_buf(),
                    message: format!(
                        "pdfinfo failed: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    ),
                });
            }
            parse_pdf_pages(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| {
                ExtractError::Io {
                    path: path.to_path_buf(),
                    message: "pdfinfo did not report Pages".into(),
                }
            })
        }
        other => Err(ExtractError::Unsupported(other)),
    }
}

fn parse_pdf_pages(output: &str) -> Option<u32> {
    output.lines().find_map(|line| {
        let value = line.strip_prefix("Pages:")?.trim();
        value.parse().ok()
    })
}

/// Read every spine document of an EPUB in order, leaving the chapter HTML as
/// the file wrote it. This is the text-extraction path: inlining styles here
/// would put CSS into the full-text index.
pub fn epub_chapters(path: &Path) -> Result<Vec<Chapter>, ExtractError> {
    epub_chapters_impl(path, false)
}

/// Read every spine document for display. Stylesheets listed in the manifest
/// are inlined (with network CSS stripped), so the sandboxed reader gets the
/// book's typography without ZIP or network access.
pub fn reader_chapters(path: &Path) -> Result<Vec<Chapter>, ExtractError> {
    epub_chapters_impl(path, true)
}

fn epub_chapters_impl(path: &Path, styles: bool) -> Result<Vec<Chapter>, ExtractError> {
    let file = File::open(path).map_err(|e| io_error(path, e))?;
    let mut zip = ZipArchive::new(file).map_err(|e| ExtractError::Zip(e.to_string()))?;
    let container = read_zip_text(&mut zip, "META-INF/container.xml")?;
    let container_doc =
        Document::parse(&container).map_err(|e| ExtractError::Xml(e.to_string()))?;
    let opf_path = container_doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .ok_or(ExtractError::NoContainer)?;
    let opf = read_zip_text(&mut zip, opf_path)?;
    let opf_doc = Document::parse(&opf).map_err(|e| ExtractError::Xml(e.to_string()))?;
    let opf_dir = Path::new(opf_path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();

    let mut manifest = std::collections::BTreeMap::new();
    let mut stylesheets = Vec::new();
    for item in opf_doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "item")
    {
        if let (Some(id), Some(href)) = (item.attribute("id"), item.attribute("href")) {
            manifest.insert(id.to_string(), href.to_string());
            if styles
                && (item.attribute("media-type") == Some("text/css")
                    || href.to_ascii_lowercase().ends_with(".css"))
            {
                stylesheets.push(href.to_string());
            }
        }
    }
    let mut css = String::new();
    for href in &stylesheets {
        let zip_name = join_zip_path(&opf_dir, href);
        if let Ok(text) = read_zip_text(&mut zip, &zip_name) {
            if !css.is_empty() {
                css.push('\n');
            }
            css.push_str(&sanitize_css(&text));
        }
    }

    let mut chapters = Vec::new();
    for itemref in opf_doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "itemref")
    {
        let Some(idref) = itemref.attribute("idref") else {
            continue;
        };
        let Some(href) = manifest.get(idref) else {
            continue;
        };
        let zip_name = join_zip_path(&opf_dir, href);
        let Ok(html) = read_zip_text(&mut zip, &zip_name) else {
            continue;
        };
        let mut html = inline_image_sources(&mut zip, &zip_name, &html);
        if styles && !css.is_empty() {
            html = inject_css(&html, &css);
        }
        let index = chapters.len();
        chapters.push(Chapter {
            index,
            href: zip_name,
            title: chapter_title(&html, index),
            html,
        });
    }
    if chapters.is_empty() {
        return Err(ExtractError::Unsupported(Format::Epub));
    }
    Ok(chapters)
}

/// Inline relative `<img src="...">` targets as data URIs. The reader iframe
/// has no access to the EPUB ZIP, so an untouched relative path is a broken
/// image; a cover or illustration is often the only content on a page.
///
/// Only images are inlined here. `reader_chapters` adds the manifest's
/// stylesheets; `book_text` deliberately uses the unstyled path.
fn inline_image_sources(zip: &mut ZipArchive<File>, chapter_path: &str, html: &str) -> String {
    let dir = Path::new(chapter_path)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = find_ascii_case_insensitive(rest, "src=") {
        out.push_str(&rest[..at + 4]);
        rest = &rest[at + 4..];
        let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let after = &rest[quote.len_utf8()..];
        let Some(end) = after.find(quote) else {
            continue;
        };
        let src = &after[..end];
        if is_relative_image(src) {
            let zip_name = join_zip_path(&dir, src);
            if let Ok(bytes) = read_zip_bytes(zip, &zip_name) {
                let mime = image_mime(&zip_name);
                use base64::Engine;
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                out.push(quote);
                out.push_str("data:");
                out.push_str(mime);
                out.push_str(";base64,");
                out.push_str(&encoded);
                out.push(quote);
                rest = &after[end + quote.len_utf8()..];
                continue;
            }
        }
        out.push(quote);
        out.push_str(src);
        out.push(quote);
        rest = &after[end + quote.len_utf8()..];
    }
    out.push_str(rest);
    out
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let lower = haystack.to_ascii_lowercase();
    lower.find(needle)
}

fn is_relative_image(src: &str) -> bool {
    let src = src.trim();
    !src.is_empty()
        && !src.starts_with('#')
        && !src.starts_with("data:")
        && !src.starts_with("http:")
        && !src.starts_with("https:")
        && !src.starts_with("//")
        && src.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "bmp"
            )
        })
}

fn image_mime(name: &str) -> &'static str {
    match name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// Remove constructs that could fetch from the network or break out of the
/// inlined `<style>` element. Text typography survives; `@import` and every
/// `url()` target become `none`.
fn sanitize_css(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = find_ascii_case_insensitive(rest, "@import") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match rest.find(';') {
            Some(end) => rest = &rest[end + 1..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    let mut clean = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(at) = find_ascii_case_insensitive(rest, "url(") {
        clean.push_str(&rest[..at]);
        clean.push_str("none");
        rest = &rest[at + 4..];
        match rest.find(')') {
            Some(end) => rest = &rest[end + 1..],
            None => {
                rest = "";
                break;
            }
        }
    }
    clean.push_str(rest);
    // An HTML parser would end the <style> element at this sequence.
    clean
        .replace("</style", "<\\/style")
        .replace("</STYLE", "<\\/STYLE")
}

fn inject_css(html: &str, css: &str) -> String {
    let style = format!("<style>{css}</style>");
    if let Some(at) = find_ascii_case_insensitive(html, "</head>") {
        let mut out = String::with_capacity(html.len() + style.len());
        out.push_str(&html[..at]);
        out.push_str(&style);
        out.push_str(&html[at..]);
        out
    } else {
        format!("{style}{html}")
    }
}

fn chapter_title(html: &str, index: usize) -> String {
    for tag in ["title", "h1", "h2"] {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        let lower = html.to_ascii_lowercase();
        if let Some(start) = lower.find(&open) {
            if let Some(end) = lower[start + open.len()..].find(&close) {
                let text = html[start + open.len()..start + open.len() + end].trim();
                if !text.is_empty() {
                    return strip_tags(text);
                }
            }
        }
    }
    format!("Chapter {}", index + 1)
}

fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for ch in text.chars() {
        match ch {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

fn extract_epub(path: &Path) -> Result<Extraction, ExtractError> {
    let file = File::open(path).map_err(|e| io_error(path, e))?;
    let mut zip = ZipArchive::new(file).map_err(|e| ExtractError::Zip(e.to_string()))?;

    let container = read_zip_text(&mut zip, "META-INF/container.xml")?;
    let container_doc =
        Document::parse(&container).map_err(|e| ExtractError::Xml(e.to_string()))?;
    let opf_path = container_doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .ok_or(ExtractError::NoContainer)?;

    let opf = read_zip_text(&mut zip, opf_path)?;
    let opf_doc = Document::parse(&opf).map_err(|e| ExtractError::Xml(e.to_string()))?;
    let opf_dir = Path::new(opf_path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();

    let mut meta = ExtractedMetadata::default();
    let mut warnings = Vec::new();
    let mut cover_id: Option<String> = None;
    let mut epub3_series: Option<(String, Option<String>)> = None;

    for node in opf_doc.descendants().filter(Node::is_element) {
        let name = node.tag_name().name();
        let namespace = node.tag_name().namespace().unwrap_or_default();
        if namespace == "http://purl.org/dc/elements/1.1/" {
            match name {
                "title" if meta.title.is_none() => meta.title = text_of(node),
                "creator" => push_unique(&mut meta.authors, text_of(node)),
                "subject" => {
                    if let Some(subject) = text_of(node) {
                        push_unique(&mut meta.tags, Some(subject));
                    }
                }
                "language" if meta.language.is_none() => meta.language = text_of(node),
                "publisher" if meta.publisher.is_none() => meta.publisher = text_of(node),
                "description" if meta.description.is_none() => meta.description = text_of(node),
                "identifier" => {
                    if let Some(value) = text_of(node) {
                        let value = value.trim();
                        if value.is_empty() {
                            continue;
                        }
                        // An `opf:scheme=""` attribute is common in the wild;
                        // treating the empty string as a scheme would produce an
                        // identifier Calibre's (book, type) key cannot store.
                        let scheme = node
                            .attributes()
                            .find(|a| a.name() == "scheme")
                            .map(|a| a.value().trim().to_string())
                            .filter(|s| !s.is_empty())
                            .or_else(|| value.strip_prefix("urn:isbn:").map(|_| "isbn".to_string()))
                            .unwrap_or_else(|| "uuid".to_string());
                        let value = value
                            .strip_prefix("urn:isbn:")
                            .unwrap_or(value)
                            .trim()
                            .to_string();
                        if !value.is_empty() {
                            meta.identifiers.push((scheme.to_lowercase(), value));
                        }
                    }
                }
                _ => {}
            }
            continue;
        }

        if name == "meta" {
            let attr = |key: &str| {
                node.attributes()
                    .find(|a| a.name() == key)
                    .map(|a| a.value().to_string())
            };
            match (attr("name").as_deref(), attr("property").as_deref()) {
                (Some("calibre:series"), _) => {
                    if let Some(content) = attr("content").filter(|s| !s.trim().is_empty()) {
                        meta.series = Some(content);
                    }
                }
                (Some("calibre:series_index"), _) => {
                    meta.series_index = attr("content").and_then(|s| s.parse().ok());
                }
                (Some("cover"), _) => cover_id = attr("content"),
                (_, Some("belongs-to-collection")) => {
                    if let Some(title) = text_of(node) {
                        let id = attr("id");
                        let collection_type = attr("collection-type");
                        if collection_type.as_deref() != Some("set") {
                            epub3_series = Some((title, id));
                        }
                    }
                }
                (_, Some("group-position")) => {
                    if let Some(value) = text_of(node).and_then(|s| s.parse().ok()) {
                        meta.series_index = Some(value);
                    }
                }
                _ => {}
            }
        }
    }

    if meta.series.is_none() {
        if let Some((title, _)) = epub3_series {
            meta.series = Some(title);
        }
    }

    // Manifest and cover selection.
    let mut manifest: Vec<(String, String, String, String)> = Vec::new();
    let mut guide_cover: Option<String> = None;
    for node in opf_doc.descendants().filter(Node::is_element) {
        match node.tag_name().name() {
            "item" => {
                let id = node.attribute("id").unwrap_or_default().to_string();
                let href = node.attribute("href").unwrap_or_default().to_string();
                let media_type = node.attribute("media-type").unwrap_or_default().to_string();
                let properties = node.attribute("properties").unwrap_or_default().to_string();
                manifest.push((id, href, media_type, properties));
            }
            "reference" if node.attribute("type") == Some("cover") => {
                guide_cover = node.attribute("href").map(str::to_string);
            }
            _ => {}
        }
    }

    let mut cover_href: Option<String> = None;
    if let Some(id) = cover_id.as_deref() {
        cover_href = manifest
            .iter()
            .find(|(item_id, _, _, _)| item_id == id)
            .map(|(_, href, _, _)| href.clone());
    }
    if cover_href.is_none() {
        cover_href = manifest
            .iter()
            .find(|(_, _, _, properties)| properties.split_whitespace().any(|p| p == "cover-image"))
            .map(|(_, href, _, _)| href.clone());
    }
    if cover_href.is_none() {
        cover_href = guide_cover;
    }

    if let Some(href) = cover_href {
        let entry_name = join_zip_path(&opf_dir, &href);
        match read_zip_bytes(&mut zip, &entry_name) {
            Ok(bytes) if !bytes.is_empty() => {
                let extension = cover_extension_from_path(&entry_name);
                meta.cover = Some(Cover { bytes, extension });
            }
            Ok(_) => warnings.push(format!("cover {entry_name} is empty")),
            Err(_) => warnings.push(format!("cover {entry_name} is not in the container")),
        }
    } else {
        warnings.push("EPUB has no cover reference".into());
    }

    Ok(Extraction {
        format: Format::Epub,
        metadata: meta,
        warnings,
    })
}

fn read_zip_text(zip: &mut ZipArchive<File>, name: &str) -> Result<String, ExtractError> {
    let bytes = read_zip_bytes(zip, name)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_zip_bytes(zip: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>, ExtractError> {
    let mut entry = zip
        .by_name(name)
        .map_err(|e| ExtractError::Zip(format!("{name}: {e}")))?;
    let mut bytes = Vec::new();
    entry
        .read_to_end(&mut bytes)
        .map_err(|e| ExtractError::Zip(format!("{name}: {e}")))?;
    Ok(bytes)
}

fn join_zip_path(dir: &Path, href: &str) -> String {
    let href = percent_decode(href);
    let joined = if dir.as_os_str().is_empty() {
        PathBuf::from(&href)
    } else {
        dir.join(&href)
    };
    // ZIP entry names always use `/`, while `PathBuf` uses `\` on Windows.
    // Normalise before splitting so a nested media path is not one segment.
    let joined = joined.to_string_lossy().replace('\\', "/");
    let mut parts: Vec<String> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_string()),
        }
    }
    parts.join("/")
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&value[i + 1..i + 3], 16) {
                out.push(byte as char);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// CBZ
// ---------------------------------------------------------------------------

fn extract_cbz(path: &Path) -> Result<Extraction, ExtractError> {
    let file = File::open(path).map_err(|e| io_error(path, e))?;
    let mut zip = ZipArchive::new(file).map_err(|e| ExtractError::Zip(e.to_string()))?;
    let mut meta = ExtractedMetadata::default();
    let mut warnings = Vec::new();

    let comic_info_name = (0..zip.len()).find_map(|i| {
        let entry = zip.by_index(i).ok()?;
        let name = entry.name().to_string();
        if name.to_ascii_lowercase().ends_with("comicinfo.xml") {
            Some(name)
        } else {
            None
        }
    });

    if let Some(name) = comic_info_name {
        let xml = read_zip_text(&mut zip, &name)?;
        let doc = Document::parse(&xml).map_err(|e| ExtractError::Xml(e.to_string()))?;
        for node in doc.descendants().filter(Node::is_element) {
            let value = text_of(node).unwrap_or_default();
            match node.tag_name().name() {
                "Title" if meta.title.is_none() => meta.title = non_empty(value),
                "Series" if meta.series.is_none() => meta.series = non_empty(value),
                "Number" => meta.series_index = value.trim().parse().ok(),
                "Writer" => {
                    for author in value.split(',') {
                        push_unique(&mut meta.authors, non_empty(author.trim().to_string()));
                    }
                }
                "Genre" => {
                    for tag in value.split(',') {
                        push_unique(&mut meta.tags, non_empty(tag.trim().to_string()));
                    }
                }
                "Publisher" if meta.publisher.is_none() => meta.publisher = non_empty(value),
                "Summary" if meta.description.is_none() => meta.description = non_empty(value),
                "LanguageISO" if meta.language.is_none() => meta.language = non_empty(value),
                _ => {}
            }
        }
    } else {
        warnings.push("CBZ has no ComicInfo.xml".into());
    }

    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index(i) else {
            continue;
        };
        let name = entry.name().to_string();
        if is_image(&name) {
            let extension = cover_extension_from_path(&name);
            drop(entry);
            if let Ok(bytes) = read_zip_bytes(&mut zip, &name) {
                if !bytes.is_empty() {
                    meta.cover = Some(Cover { bytes, extension });
                }
            }
            break;
        }
    }
    if meta.cover.is_none() {
        warnings.push("CBZ has no page image".into());
    }

    Ok(Extraction {
        format: Format::Cbz,
        metadata: meta,
        warnings,
    })
}

fn is_image(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".gif", ".webp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn cover_extension_from_path(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "png"
    } else if lower.ends_with(".gif") {
        "gif"
    } else if lower.ends_with(".webp") {
        "webp"
    } else {
        "jpg"
    }
}

// ---------------------------------------------------------------------------
// MOBI / AZW3
// ---------------------------------------------------------------------------

fn extract_mobi(path: &Path, format: Format) -> Result<Extraction, ExtractError> {
    let bytes = std::fs::read(path).map_err(|e| io_error(path, e))?;
    if bytes.len() < 78 || bytes.get(60..68) != Some(b"BOOKMOBI") {
        return Err(ExtractError::Unsupported(format));
    }
    let record_count = be_u16(&bytes, 76).unwrap_or(0) as usize;
    let table_end = 78 + record_count * 8;
    if record_count == 0 || table_end > bytes.len() {
        return Err(ExtractError::Unsupported(format));
    }
    let records: Vec<usize> = (0..record_count)
        .filter_map(|i| be_u32(&bytes, 78 + i * 8).map(|v| v as usize))
        .collect();
    let record0 = records
        .first()
        .and_then(|start| bytes.get(*start..records.get(1).copied().unwrap_or(bytes.len())))
        .ok_or(ExtractError::Unsupported(format))?;

    if record0.get(16..20) != Some(b"MOBI") {
        return Err(ExtractError::Unsupported(format));
    }
    let header_len = be_u32(record0, 20).unwrap_or(0) as usize;
    if header_len < 116 {
        return Err(ExtractError::Unsupported(format));
    }

    let mut meta = ExtractedMetadata::default();
    let mut warnings = Vec::new();

    let name_offset = be_u32(record0, 84).unwrap_or(0) as usize;
    let name_len = be_u32(record0, 88).unwrap_or(0) as usize;
    if let Some(title) = record0.get(name_offset..name_offset.saturating_add(name_len)) {
        meta.title = non_empty(String::from_utf8_lossy(title).trim().to_string());
    }

    let mut cover_offset: Option<u32> = None;
    let exth_flags = be_u32(record0, 112).unwrap_or(0);
    if exth_flags & 0x40 != 0 {
        let exth_at = 16 + header_len;
        if let Some(exth) = record0.get(exth_at..) {
            parse_exth(exth, &mut meta, &mut cover_offset, &mut warnings);
        } else {
            warnings.push("MOBI EXTH header is outside the first record".into());
        }
    }

    let first_image = be_u32(record0, 92).unwrap_or(0) as usize;
    if let Some(offset) = cover_offset {
        let image_record = first_image + offset as usize;
        if let Some(&start) = records.get(image_record) {
            let end = records
                .get(image_record + 1)
                .copied()
                .unwrap_or(bytes.len());
            if let Some(image) = bytes.get(start..end) {
                if !image.is_empty() {
                    meta.cover = Some(Cover {
                        extension: image_extension(image),
                        bytes: image.to_vec(),
                    });
                }
            }
        } else {
            warnings.push(format!("cover record {image_record} is missing"));
        }
    }

    Ok(Extraction {
        format,
        metadata: meta,
        warnings,
    })
}

fn parse_exth(
    exth: &[u8],
    meta: &mut ExtractedMetadata,
    cover_offset: &mut Option<u32>,
    warnings: &mut Vec<String>,
) {
    if exth.get(0..4) != Some(b"EXTH") {
        warnings.push("MOBI EXTH magic is missing".into());
        return;
    }
    let total = be_u32(exth, 4).unwrap_or(0) as usize;
    let count = be_u32(exth, 8).unwrap_or(0) as usize;
    let end = total.min(exth.len());
    let mut at = 12usize;
    for _ in 0..count {
        if at + 8 > end {
            break;
        }
        let kind = be_u32(exth, at).unwrap_or(0);
        let len = be_u32(exth, at + 4).unwrap_or(0) as usize;
        if len < 8 || at + len > end {
            break;
        }
        let value = &exth[at + 8..at + len];
        match kind {
            100 => push_unique(&mut meta.authors, exth_string(value)),
            101 if meta.publisher.is_none() => meta.publisher = exth_string(value),
            105 => push_unique(&mut meta.tags, exth_string(value)),
            201 => *cover_offset = be_u32(value, 0),
            503 if meta.title.is_none() => meta.title = exth_string(value),
            _ => {}
        }
        at += (len + 3) & !3;
    }
}

fn exth_string(bytes: &[u8]) -> Option<String> {
    non_empty(
        String::from_utf8_lossy(bytes)
            .trim_end_matches('\0')
            .trim()
            .to_string(),
    )
}

fn image_extension(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        "jpg"
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else {
        "jpg"
    }
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

fn extract_pdf(path: &Path) -> Extraction {
    let mut metadata = ExtractedMetadata::default();
    let mut warnings = Vec::new();

    match Command::new("pdfinfo").arg(path).output() {
        Ok(out) if out.status.success() => {
            parse_pdfinfo(&String::from_utf8_lossy(&out.stdout), &mut metadata);
        }
        Ok(out) => warnings.push(format!(
            "pdfinfo failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(error) => warnings.push(format!("pdfinfo is not available: {error}")),
    }

    match render_pdf_cover(path) {
        Ok(Some(bytes)) => {
            metadata.cover = Some(Cover {
                bytes,
                extension: "jpg",
            });
        }
        Ok(None) => warnings.push("pdftoppm produced no cover".into()),
        Err(error) => warnings.push(error),
    }

    Extraction {
        format: Format::Pdf,
        metadata,
        warnings,
    }
}

fn parse_pdfinfo(output: &str, meta: &mut ExtractedMetadata) {
    for line in output.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "Title" if meta.title.is_none() => meta.title = Some(value.to_string()),
            "Author" => {
                for author in value.split([';', '&']) {
                    push_unique(&mut meta.authors, non_empty(author.trim().to_string()));
                }
            }
            "Subject" if meta.description.is_none() => meta.description = Some(value.to_string()),
            "Keywords" => {
                for tag in value.split([',', ';']) {
                    push_unique(&mut meta.tags, non_empty(tag.trim().to_string()));
                }
            }
            "Publisher" if meta.publisher.is_none() => meta.publisher = Some(value.to_string()),
            _ => {}
        }
    }
}

/// Render the first page to a temporary JPEG. `pdftoppm -singlefile` writes
/// exactly `<prefix>.jpg`, so the cleanup is one known path.
fn render_pdf_cover(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let prefix = std::env::temp_dir().join(format!(
        "lorebook-cover-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let output = Command::new("pdftoppm")
        .args(["-f", "1", "-l", "1", "-singlefile", "-jpeg", "-r", "100"])
        .arg(path)
        .arg(&prefix)
        .output();
    let jpg = prefix.with_extension("jpg");
    let result = match output {
        Ok(out) if out.status.success() => std::fs::read(&jpg).map_err(|e| e.to_string()),
        Ok(out) => Err(format!(
            "pdftoppm failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(error) => Err(format!("pdftoppm is not available: {error}")),
    };
    let _ = std::fs::remove_file(&jpg);
    result.map(Some)
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn io_error(path: &Path, error: std::io::Error) -> ExtractError {
    ExtractError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    }
}

fn text_of(node: Node<'_, '_>) -> Option<String> {
    node.text()
        .map(|s| s.trim().to_string())
        .and_then(non_empty)
}

fn non_empty(value: String) -> Option<String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value)
    }
}

fn push_unique(list: &mut Vec<String>, value: Option<String>) {
    if let Some(value) = value {
        if !list.iter().any(|v| v == &value) {
            list.push(value);
        }
    }
}

fn be_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

// Keep `Write` in scope for the crate's own tests and future cover writers.
#[allow(dead_code)]
fn _write_all(mut writer: impl Write, bytes: &[u8]) -> std::io::Result<()> {
    writer.write_all(bytes)
}

/// Strip markup down to readable text. Deliberately small: it skips tags,
/// decodes the five XML entities and `&nbsp;`, and collapses whitespace. It is
/// for indexing, not for rendering.
pub fn plain_text(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut chars = html.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            '&' if !in_tag => {
                let mut entity = String::new();
                while let Some(next) = chars.peek().copied() {
                    if next == ';' || entity.len() > 8 {
                        break;
                    }
                    entity.push(next);
                    chars.next();
                }
                if chars.peek() == Some(&';') {
                    chars.next();
                }
                text.push_str(match entity.as_str() {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" | "#39" => "'",
                    "nbsp" => " ",
                    _ => "",
                });
            }
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The readable text of a book, for the full-text index.
pub fn book_text(path: &Path) -> Result<String, ExtractError> {
    match sniff(path)? {
        Format::Epub => {
            let chapters = epub_chapters(path)?;
            Ok(chapters
                .iter()
                .map(|chapter| format!("{}\n\n{}", chapter.title, plain_text(&chapter.html)))
                .collect::<Vec<_>>()
                .join("\n\n"))
        }
        Format::Txt => std::fs::read_to_string(path).map_err(|e| io_error(path, e)),
        Format::Pdf => {
            let output = std::process::Command::new("pdftotext")
                .arg(path)
                .arg("-")
                .output()
                .map_err(|e| io_error(path, e))?;
            if !output.status.success() {
                return Err(ExtractError::Io {
                    path: path.to_path_buf(),
                    message: String::from_utf8_lossy(&output.stderr).into_owned(),
                });
            }
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        format => Err(ExtractError::Unsupported(format)),
    }
}
