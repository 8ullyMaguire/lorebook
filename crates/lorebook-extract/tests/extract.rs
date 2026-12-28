//! Extraction tests build the smallest real files that exercise each reader.
//!
//! No fixture is checked in: a ZIP built here is a real ZIP, and a MOBI built
//! here is a real PalmDB/MOBI/EXTH container. A hand-written parser that only
//! agrees with a hand-written fixture would prove nothing about files users
//! actually have.

use lorebook_extract::{capability, extract, sniff, ExtractError, Format};
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xFF\xD9";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "lorebook-extract-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("fixture dir");
        Fixture { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn zip(&self, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = self.path(name);
        let file = File::create(&path).expect("create zip");
        let mut zip = ZipWriter::new(file);
        for (entry, bytes) in entries {
            let method = if *entry == "mimetype" {
                CompressionMethod::Stored
            } else {
                CompressionMethod::Deflated
            };
            zip.start_file(
                *entry,
                SimpleFileOptions::default().compression_method(method),
            )
            .expect("start zip entry");
            zip.write_all(bytes).expect("write zip entry");
        }
        zip.finish().expect("finish zip");
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;

fn opf() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" xmlns:opf="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Embedded Title</dc:title>
    <dc:creator>Embedded Author</dc:creator>
    <dc:creator>Second Author</dc:creator>
    <dc:language>en</dc:language>
    <dc:publisher>Embedded Press</dc:publisher>
    <dc:description>An embedded description.</dc:description>
    <dc:subject>Fantasy</dc:subject>
    <dc:subject>Adventure</dc:subject>
    <dc:identifier opf:scheme="ISBN">9780000000001</dc:identifier>
    <meta name="calibre:series" content="Calibre Series"/>
    <meta name="calibre:series_index" content="3"/>
    <meta name="cover" content="cover-img"/>
  </metadata>
  <manifest>
    <item id="cover-img" href="images/cover.jpg" media-type="image/jpeg" properties="cover-image"/>
    <item id="css" href="styles/book.css" media-type="text/css"/>
    <item id="chapter" href="chapter.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="chapter"/>
  </spine>
</package>"#
}

fn epub(fx: &Fixture, name: &str) -> PathBuf {
    fx.zip(
        name,
        &[
            ("mimetype", b"application/epub+zip"),
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", opf().as_bytes()),
            ("OEBPS/images/cover.jpg", JPEG),
            (
                "OEBPS/styles/book.css",
                b"p { color: #123456; }\n@import url(\"http://example.com/x.css\");\n.x { background: url(https://example.com/x.png); }\n",
            ),
            (
                "OEBPS/chapter.xhtml",
                b"<html><body><p>text</p><img src=\"images/cover.jpg\" alt=\"cover\"/></body></html>",
            ),
        ],
    )
}

#[test]
fn sniffs_epub_from_the_container_not_the_extension() {
    let fx = Fixture::new("sniff-epub");
    let path = epub(&fx, "no-extension");
    assert_eq!(sniff(&path).unwrap(), Format::Epub);
}

#[test]
fn epub_metadata_and_cover_are_extracted() {
    let fx = Fixture::new("epub");
    let path = epub(&fx, "book.epub");
    let found = extract(&path).expect("extract epub");

    assert_eq!(found.format, Format::Epub);
    assert_eq!(found.metadata.title.as_deref(), Some("Embedded Title"));
    assert_eq!(
        found.metadata.authors,
        vec!["Embedded Author".to_string(), "Second Author".to_string()]
    );
    assert_eq!(found.metadata.series.as_deref(), Some("Calibre Series"));
    assert_eq!(found.metadata.series_index, Some(3.0));
    assert_eq!(found.metadata.language.as_deref(), Some("en"));
    assert_eq!(found.metadata.publisher.as_deref(), Some("Embedded Press"));
    assert_eq!(
        found.metadata.description.as_deref(),
        Some("An embedded description.")
    );
    assert_eq!(
        found.metadata.tags,
        vec!["Fantasy".to_string(), "Adventure".to_string()]
    );
    assert_eq!(
        found.metadata.identifiers,
        vec![("isbn".to_string(), "9780000000001".to_string())]
    );

    let cover = found.metadata.cover.expect("cover");
    assert_eq!(cover.bytes, JPEG);
    assert_eq!(cover.extension, "jpg");
}

#[test]
fn empty_identifier_scheme_or_value_is_skipped() {
    let fx = Fixture::new("empty-identifier");
    let opf = opf().replace(
        r#"<dc:identifier opf:scheme="ISBN">9780000000001</dc:identifier>"#,
        r#"<dc:identifier opf:scheme="">9780000000001</dc:identifier>
    <dc:identifier opf:scheme="   ">9780000000003</dc:identifier>
    <dc:identifier opf:scheme="ISBN">9780000000002</dc:identifier>
    <dc:identifier opf:scheme="uuid">   </dc:identifier>
    <dc:identifier opf:scheme="uuid"></dc:identifier>"#,
    );
    let path = fx.zip(
        "book.epub",
        &[
            ("mimetype", b"application/epub+zip"),
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
        ],
    );

    let found = extract(&path).expect("extract epub");
    for (scheme, value) in &found.metadata.identifiers {
        assert!(!scheme.trim().is_empty(), "empty scheme kept: {scheme:?}");
        assert!(!value.trim().is_empty(), "empty value kept: {value:?}");
    }
    assert!(found
        .metadata
        .identifiers
        .contains(&("isbn".to_string(), "9780000000002".to_string())));
}

#[test]
fn epub3_series_is_a_fallback_when_calibre_meta_is_absent() {
    let fx = Fixture::new("epub3-series");
    let opf = opf()
        .replace(
            r#"<meta name="calibre:series" content="Calibre Series"/>"#,
            "",
        )
        .replace(
            r#"<meta name="calibre:series_index" content="3"/>"#,
            r##"<meta property="belongs-to-collection" id="series">EPUB3 Series</meta>
    <meta refines="#series" property="group-position">4</meta>"##,
        );
    let path = fx.zip(
        "book.epub",
        &[
            ("mimetype", b"application/epub+zip"),
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
            ("OEBPS/images/cover.jpg", JPEG),
        ],
    );

    let found = extract(&path).expect("extract epub3");
    assert_eq!(found.metadata.series.as_deref(), Some("EPUB3 Series"));
    assert_eq!(found.metadata.series_index, Some(4.0));
}

#[test]
fn cbz_reads_comic_info_and_uses_the_first_image_as_cover() {
    let fx = Fixture::new("cbz");
    let comic = r#"<?xml version="1.0"?>
<ComicInfo>
  <Title>Comic Title</Title>
  <Series>Comic Series</Series>
  <Number>2</Number>
  <Writer>Writer One, Writer Two</Writer>
  <Genre>Fantasy, Adventure</Genre>
  <Publisher>Comic Press</Publisher>
  <Summary>A comic summary.</Summary>
  <LanguageISO>en</LanguageISO>
  <Web>https://example.test/comic</Web>
</ComicInfo>"#;
    let path = fx.zip(
        "comic.cbz",
        &[
            ("ComicInfo.xml", comic.as_bytes()),
            ("pages/001.png", PNG),
            ("pages/002.png", PNG),
        ],
    );

    let found = extract(&path).expect("extract cbz");
    assert_eq!(found.format, Format::Cbz);
    assert_eq!(found.metadata.title.as_deref(), Some("Comic Title"));
    assert_eq!(
        found.metadata.authors,
        vec!["Writer One".to_string(), "Writer Two".to_string()]
    );
    assert_eq!(found.metadata.series.as_deref(), Some("Comic Series"));
    assert_eq!(found.metadata.series_index, Some(2.0));
    assert_eq!(
        found.metadata.tags,
        vec!["Fantasy".to_string(), "Adventure".to_string()]
    );
    let cover = found.metadata.cover.expect("cover");
    assert_eq!(cover.bytes, PNG);
    assert_eq!(cover.extension, "png");
}

fn be_u16(buf: &mut [u8], at: usize, value: u16) {
    buf[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

fn be_u32(buf: &mut [u8], at: usize, value: u32) {
    buf[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

fn exth_record(out: &mut Vec<u8>, kind: u32, data: &[u8]) {
    let len = 8 + data.len();
    out.extend_from_slice(&kind.to_be_bytes());
    out.extend_from_slice(&(len as u32).to_be_bytes());
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn mobi(fx: &Fixture, name: &str) -> PathBuf {
    let title = b"MOBI Title";
    let mut exth = Vec::new();
    exth.extend_from_slice(b"EXTH");
    exth.extend_from_slice(&0u32.to_be_bytes()); // length, patched below
    exth.extend_from_slice(&4u32.to_be_bytes());
    exth_record(&mut exth, 100, b"MOBI Author");
    exth_record(&mut exth, 101, b"MOBI Press");
    exth_record(&mut exth, 105, b"Science Fiction");
    exth_record(&mut exth, 201, &0u32.to_be_bytes());
    let exth_len = exth.len() as u32;
    exth[4..8].copy_from_slice(&exth_len.to_be_bytes());

    let mobi_header_len = 232usize;
    let exth_at = 16 + mobi_header_len;
    let title_at = exth_at + exth.len();
    let mut record0 = vec![0u8; title_at + title.len()];
    // PalmDOC header.
    be_u16(&mut record0, 0, 1);
    be_u32(&mut record0, 8, 1);
    // MOBI header.
    record0[16..20].copy_from_slice(b"MOBI");
    be_u32(&mut record0, 20, mobi_header_len as u32);
    be_u32(&mut record0, 24, 2);
    be_u32(&mut record0, 28, 65001);
    be_u32(&mut record0, 84, title_at as u32);
    be_u32(&mut record0, 88, title.len() as u32);
    be_u32(&mut record0, 92, 1); // first image record
    be_u32(&mut record0, 112, 0x40); // EXTH present
    record0[exth_at..exth_at + exth.len()].copy_from_slice(&exth);
    record0[title_at..].copy_from_slice(title);

    let record0_at = 78 + 16;
    let record1_at = record0_at + record0.len();
    let mut out = vec![0u8; record1_at + JPEG.len()];
    out[0..8].copy_from_slice(b"MOBITest");
    out[60..68].copy_from_slice(b"BOOKMOBI");
    be_u16(&mut out, 76, 2);
    be_u32(&mut out, 78, record0_at as u32);
    be_u32(&mut out, 86, record1_at as u32);
    out[record0_at..record0_at + record0.len()].copy_from_slice(&record0);
    out[record1_at..].copy_from_slice(JPEG);

    let path = fx.path(name);
    fs::write(&path, out).expect("write mobi");
    path
}

#[test]
fn mobi_reads_exth_metadata_and_cover() {
    let fx = Fixture::new("mobi");
    let path = mobi(&fx, "book.mobi");
    assert_eq!(sniff(&path).unwrap(), Format::Mobi);

    let found = extract(&path).expect("extract mobi");
    assert_eq!(found.format, Format::Mobi);
    assert_eq!(found.metadata.title.as_deref(), Some("MOBI Title"));
    assert_eq!(found.metadata.authors, vec!["MOBI Author".to_string()]);
    assert_eq!(found.metadata.publisher.as_deref(), Some("MOBI Press"));
    assert_eq!(found.metadata.tags, vec!["Science Fiction".to_string()]);
    let cover = found.metadata.cover.expect("cover");
    assert_eq!(cover.bytes, JPEG);
    assert_eq!(cover.extension, "jpg");
}

#[test]
fn sniffing_uses_magic_bytes_for_pdf_cbr_and_djvu() {
    let fx = Fixture::new("sniff-magic");
    let pdf = fx.path("book.pdf");
    fs::write(&pdf, b"%PDF-1.7\n").unwrap();
    assert_eq!(sniff(&pdf).unwrap(), Format::Pdf);

    let cbr = fx.path("book.cbr");
    fs::write(&cbr, b"Rar!\x1a\x07\x00").unwrap();
    assert_eq!(sniff(&cbr).unwrap(), Format::Cbr);

    let djvu = fx.path("book.djvu");
    fs::write(&djvu, b"AT&TFORM\x00\x00\x00\x00DJVU").unwrap();
    assert_eq!(sniff(&djvu).unwrap(), Format::Djvu);
}

#[test]
fn plain_text_is_extension_only_and_has_no_embedded_cover() {
    let fx = Fixture::new("txt");
    let path = fx.path("notes.txt");
    fs::write(&path, b"just some text\n").unwrap();

    assert_eq!(sniff(&path).unwrap(), Format::Txt);
    let found = extract(&path).expect("extract txt");
    assert_eq!(found.format, Format::Txt);
    assert!(found.metadata.title.is_none());
    assert!(found.metadata.cover.is_none());
    assert!(
        !found.warnings.is_empty(),
        "TXT says there is nothing embedded"
    );
}

#[test]
fn the_capability_matrix_is_honest_about_scan_only_formats() {
    let epub = capability(Format::Epub);
    assert!(epub.metadata && epub.cover && epub.read && epub.write);
    let pdf = capability(Format::Pdf);
    assert!(pdf.metadata && pdf.cover && pdf.read);
    assert!(!pdf.write);
    let cbr = capability(Format::Cbr);
    assert!(!cbr.metadata && !cbr.cover && !cbr.read);
    assert!(!capability(Format::Txt).cover);
}

#[test]
fn a_broken_epub_is_an_error_not_a_panic() {
    let fx = Fixture::new("broken");
    let path = fx.path("broken.epub");
    fs::write(&path, b"PK\x03\x04not really a zip").unwrap();
    let err = extract(&path).expect_err("must fail");
    assert!(matches!(err, ExtractError::Zip(_)), "{err:?}");
}

#[test]
fn page_counts_come_from_the_spine_and_the_comic_container() {
    let fx = Fixture::new("pages");
    let epub = epub(&fx, "book.epub");
    assert_eq!(lorebook_extract::page_count(&epub).unwrap(), 1);
    let cbz = fx.zip(
        "comic.cbz",
        &[
            ("001.png", PNG),
            ("002.jpg", JPEG),
            ("ComicInfo.xml", b"<ComicInfo/>"),
        ],
    );
    assert_eq!(lorebook_extract::page_count(&cbz).unwrap(), 2);
    let txt = fx.path("notes.txt");
    fs::write(&txt, b"no pagination").unwrap();
    assert!(matches!(
        lorebook_extract::page_count(&txt),
        Err(ExtractError::Unsupported(Format::Txt))
    ));
}

#[test]
fn epub_chapters_follow_spine_order() {
    let fx = Fixture::new("chapters");
    let path = epub(&fx, "book.epub");
    let chapters = lorebook_extract::epub_chapters(&path).unwrap();
    assert_eq!(chapters.len(), 1);
    assert_eq!(chapters[0].index, 0);
    assert_eq!(chapters[0].href, "OEBPS/chapter.xhtml");
    assert_eq!(chapters[0].title, "Chapter 1");
    assert!(chapters[0].html.contains("text"));
    assert!(
        chapters[0].html.contains("data:image/jpeg;base64,"),
        "chapter image was not inlined: {}",
        chapters[0].html
    );
    assert!(
        !chapters[0].html.contains("<style>"),
        "text extraction must not carry reader CSS"
    );

    let display = lorebook_extract::reader_chapters(&path).unwrap();
    assert!(display[0].html.contains("<style>"), "{}", display[0].html);
    assert!(display[0].html.contains("color: #123456"));
    assert!(
        !display[0].html.contains("example.com") && !display[0].html.contains("@import"),
        "remote CSS survived: {}",
        display[0].html
    );
}

#[test]
fn plain_text_strips_markup_and_book_text_reads_the_spine() {
    assert_eq!(
        lorebook_extract::plain_text("<p>One &amp; two</p><p>three&nbsp;four</p>"),
        "One & two three four"
    );
    let fx = Fixture::new("book-text");
    let path = epub(&fx, "book.epub");
    let text = lorebook_extract::book_text(&path).unwrap();
    assert!(text.contains("Chapter 1"));
    assert!(text.contains("text"));

    let txt = fx.path("note.txt");
    fs::write(&txt, "The spice must flow.").unwrap();
    assert_eq!(
        lorebook_extract::book_text(&txt).unwrap(),
        "The spice must flow."
    );
}
