//! The OPF reader against a real Calibre document, and the writer against the
//! reader.

use lorebook_calibre::{from_opf, to_opf, BookMetadata, MetadataIdentifier};
use lorebook_core::Book;

/// Written by `calibredb 9.20.0` (`add --empty` + `set_metadata` +
/// `backup_metadata`) in a scratch library on 2026-12-19. Do not edit: it is
/// the reference for the shape `to_opf` must produce.
const REAL_OPF: &str = include_str!("../../../fixtures/calibre-9.20-metadata.opf");

#[test]
fn reads_a_metadata_opf_written_by_calibre() {
    let doc = from_opf(REAL_OPF).expect("a Calibre metadata.opf parses");
    assert_eq!(doc.calibre_id, Some(1));
    assert_eq!(
        doc.uuid.as_deref(),
        Some("57565b11-de46-45e3-9b8a-da86484774d2")
    );
    assert_eq!(doc.title_sort.as_deref(), Some("Long Way, The"));
    assert_eq!(
        doc.author_sort.as_deref(),
        Some("Example, Ann & Other, Bob")
    );
    assert_eq!(doc.pubdate, None, "the 0101-01-01 sentinel is no date");
    assert!(doc.timestamp.is_some());

    let edit = &doc.edit;
    assert_eq!(edit.title.as_deref(), Some("The Long Way"));
    assert_eq!(
        edit.authors.as_deref(),
        Some(["Ann Example".to_string(), "Bob Other".to_string()].as_slice())
    );
    assert_eq!(edit.series.as_deref(), Some("Voyages"));
    assert_eq!(edit.series_index, Some(2.0));
    assert_eq!(
        edit.tags.as_deref(),
        Some(["sci-fi".to_string(), "space opera".to_string()].as_slice())
    );
    assert_eq!(edit.publisher.as_deref(), Some("Pub House"));
    assert_eq!(
        edit.languages.as_deref(),
        Some(["en".to_string()].as_slice())
    );
    assert_eq!(
        edit.comments.as_deref(),
        Some("<p>A real Calibre comment.</p>")
    );
    let identifiers = edit.identifiers.as_ref().expect("two identifiers");
    assert_eq!(identifiers.len(), 2);
    assert_eq!(identifiers[0].scheme, "isbn");
    assert_eq!(identifiers[0].value, "9781234567890");
    assert_eq!(identifiers[1].scheme, "amazon");
    assert_eq!(identifiers[1].value, "B00TEST");
}

#[test]
fn to_opf_escapes_and_reads_back_every_field() {
    let book = Book {
        id: 7,
        title: "Dune & <Children>".into(),
        sort: Some("Dune & <Children>".into()),
        author_sort: Some("Herbert, Frank".into()),
        timestamp: None,
        pubdate: None,
        series_index: 1.5,
        uuid: Some("11111111-2222-3333-4444-555555555555".into()),
        has_cover: true,
        sources: vec![],
        authors: vec!["Frank Herbert".into()],
        tags: vec!["sci-fi".into()],
        series: Some("Dune \"Chronicles\"".into()),
    };
    let metadata = BookMetadata {
        publisher: Some("Chilton & Co".into()),
        languages: vec!["en".into()],
        identifiers: vec![MetadataIdentifier {
            scheme: "ISBN".into(),
            value: "9780441172719".into(),
        }],
        comments: Some("<p>Arrakis & spice.</p>".into()),
        last_modified: None,
    };
    let xml = to_opf(&book, &metadata);
    assert!(
        xml.contains("<dc:title>Dune &amp; &lt;Children&gt;</dc:title>"),
        "{xml}"
    );
    let back = from_opf(&xml).expect("to_opf produces a document from_opf reads");
    assert_eq!(back.edit.title.as_deref(), Some("Dune & <Children>"));
    assert_eq!(back.edit.series.as_deref(), Some("Dune \"Chronicles\""));
    assert_eq!(back.edit.series_index, Some(1.5));
    assert_eq!(back.edit.publisher.as_deref(), Some("Chilton & Co"));
    assert_eq!(
        back.edit.comments.as_deref(),
        Some("<p>Arrakis & spice.</p>")
    );
    assert_eq!(back.title_sort.as_deref(), Some("Dune & <Children>"));
    assert_eq!(back.author_sort.as_deref(), Some("Herbert, Frank"));
    assert_eq!(back.uuid, book.uuid);
    assert_eq!(back.calibre_id, Some(7));
    assert_eq!(
        back.edit.identifiers.as_ref().unwrap()[0].value,
        "9780441172719"
    );
    assert!(
        xml.contains("type=\"cover\""),
        "has_cover writes the guide reference"
    );
}

/// Premise for the `to_calibre_time` round trip: the column parser must keep
/// the seconds of a Calibre-written timestamp (`…+00:00`), or every applied
/// date lands on the minute.
#[test]
fn calibre_time_keeps_seconds_behind_an_offset() {
    let plain = lorebook_calibre::parse_calibre_time(Some("2026-09-26 12:13:24")).unwrap();
    let with_offset =
        lorebook_calibre::parse_calibre_time(Some("2026-09-26 12:13:24+00:00")).unwrap();
    let micro =
        lorebook_calibre::parse_calibre_time(Some("2026-09-26 12:13:24.558228+00:00")).unwrap();
    assert_eq!(with_offset, plain);
    assert_eq!(micro, plain);
}
