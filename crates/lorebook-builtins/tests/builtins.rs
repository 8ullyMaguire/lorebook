use lorebook_builtins::{parse_filename, BuiltinsPlugin};
use lorebook_kernel::{CommandRegistry, CorePlugin, Kernel};
use lorebook_library_plugin::LibraryPlugin;
use serde_json::json;
use std::fs::File;
use std::io::Write;
use std::sync::Arc;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn kernel() -> Kernel {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(LibraryPlugin::default())).unwrap();
    kernel.load(Arc::new(BuiltinsPlugin)).unwrap();
    kernel
}

fn epub_with_three_spine_items(path: &std::path::Path) {
    let label = path.file_stem().unwrap().to_string_lossy().into_owned();
    let file = File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated =
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("mimetype", stored).unwrap();
    zip.write_all(b"application/epub+zip").unwrap();
    zip.start_file("META-INF/container.xml", deflated).unwrap();
    zip.write_all(
        br#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="content.opf"/></rootfiles></container>"#,
    )
    .unwrap();
    zip.start_file("content.opf", deflated).unwrap();
    zip.write_all(
        br#"<?xml version="1.0"?><package><metadata><dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">Three</dc:title></metadata><manifest><item id="a" href="a.xhtml"/><item id="b" href="b.xhtml"/><item id="c" href="c.xhtml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/><itemref idref="c"/></spine></package>"#,
    )
    .unwrap();
    for name in ["a.xhtml", "b.xhtml", "c.xhtml"] {
        zip.start_file(name, deflated).unwrap();
        zip.write_all(format!("<html><body>chapter {label}</body></html>").as_bytes())
            .unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn filenames_parse_against_a_pattern() {
    let parsed = parse_filename("Frank Herbert - Dune", "{author} - {title}").unwrap();
    assert_eq!(parsed["author"], "Frank Herbert");
    assert_eq!(parsed["title"], "Dune");

    let parsed = parse_filename(
        "Frank Herbert - Dune 02 - Messiah",
        "{author} - {series} {series_index} - {title}",
    )
    .unwrap();
    assert_eq!(parsed["series"], "Dune");
    assert_eq!(parsed["series_index"], "02");
    assert_eq!(parsed["title"], "Messiah");

    assert!(parse_filename("No Pattern Here", "{author} - {title}").is_none());
}

#[test]
fn count_pages_reads_the_container_and_stores_the_column() {
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("Library");
    drop(lorebook_calibre::create_library(&library_path).unwrap());

    let inbox = dir.path().join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    let book_path = inbox.join("Frank Herbert - Dune.epub");
    epub_with_three_spine_items(&book_path);

    let opened = lorebook_calibre::Library::open(&library_path).unwrap();
    let report = lorebook_scan::scan(
        opened.conn(),
        &lorebook_scan::ScanRoot {
            id: 0,
            path: inbox,
            recursive: false,
        },
        &lorebook_scan::ScanOptions::default(),
    )
    .unwrap();
    assert_eq!(report.added, 1);
    let book: i64 = opened
        .conn()
        .query_row("SELECT DISTINCT book FROM book_sources", [], |row| {
            row.get(0)
        })
        .unwrap();
    lorebook_scan::import_book(
        opened.conn(),
        book,
        &library_path,
        lorebook_scan::ImportMode::Reference,
    )
    .unwrap();
    drop(opened);

    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands
        .invoke(
            "library.open",
            json!({"path": library_path.to_string_lossy()}),
        )
        .unwrap();
    commands
        .invoke(
            "column.create",
            json!({"label": "pages", "name": "Pages", "datatype": "int"}),
        )
        .unwrap();

    let counted = commands
        .invoke(
            "builtin.count_pages",
            json!({"book": book, "column": "pages"}),
        )
        .unwrap();
    assert_eq!(counted["pages"], 3);
    assert_eq!(counted["format"].as_str().unwrap().to_lowercase(), "epub");

    let values = commands
        .invoke("column.values", json!({"book": book}))
        .unwrap();
    assert_eq!(values["values"]["pages"], 3);

    let chapters = commands
        .invoke("book.chapters", json!({"book": book}))
        .unwrap();
    assert_eq!(chapters.as_array().unwrap().len(), 3);
    assert_eq!(chapters[1]["index"], 1);

    let parsed = commands
        .invoke("builtin.filename_metadata", json!({"book": book}))
        .unwrap();
    assert_eq!(parsed["parsed"]["author"], "Frank Herbert");
    assert_eq!(parsed["parsed"]["title"], "Dune");
}

#[test]
fn azw3_books_read_through_ebook_convert() {
    // The reader itself handles EPUB. An AZW3/MOBI book has no chapters in our
    // extractor, so the library converts a temporary EPUB with Calibre's own
    // tool. Skip cleanly on hosts without Calibre; this host has 9.19.
    if std::process::Command::new("ebook-convert")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("SKIP: no ebook-convert");
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("Library");
    drop(lorebook_calibre::create_library(&library_path).unwrap());
    let inbox = dir.path().join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();

    let source = inbox.join("source.epub");
    epub_with_three_spine_items(&source);
    let azw3 = inbox.join("Frank Herbert - Dune.azw3");
    let converted = std::process::Command::new("ebook-convert")
        .arg(&source)
        .arg(&azw3)
        .output()
        .unwrap();
    assert!(
        converted.status.success(),
        "ebook-convert failed: {}",
        String::from_utf8_lossy(&converted.stderr)
    );
    std::fs::remove_file(&source).unwrap();

    let opened = lorebook_calibre::Library::open(&library_path).unwrap();
    let report = lorebook_scan::scan(
        opened.conn(),
        &lorebook_scan::ScanRoot {
            id: 0,
            path: inbox,
            recursive: false,
        },
        &lorebook_scan::ScanOptions::default(),
    )
    .unwrap();
    assert_eq!(report.added, 1);
    let book: i64 = opened
        .conn()
        .query_row("SELECT DISTINCT book FROM book_sources", [], |row| {
            row.get(0)
        })
        .unwrap();
    lorebook_scan::import_book(
        opened.conn(),
        book,
        &library_path,
        lorebook_scan::ImportMode::Reference,
    )
    .unwrap();
    drop(opened);

    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands
        .invoke(
            "library.open",
            json!({"path": library_path.to_string_lossy()}),
        )
        .unwrap();
    let chapters = commands
        .invoke("book.chapters", json!({"book": book}))
        .unwrap();
    let chapters = chapters.as_array().unwrap();
    assert!(!chapters.is_empty(), "converted book has no chapters");
    assert!(
        chapters
            .iter()
            .any(|chapter| chapter["html"].as_str().unwrap_or("").contains("chapter")),
        "converted chapters did not contain the original text: {chapters:?}"
    );
}

#[test]
fn conversion_exports_through_ebook_convert() {
    if std::process::Command::new("ebook-convert")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("ebook-convert is absent; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("Library");
    drop(lorebook_calibre::create_library(&library_path).unwrap());
    let inbox = dir.path().join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    epub_with_three_spine_items(&inbox.join("convert.epub"));
    let opened = lorebook_calibre::Library::open(&library_path).unwrap();
    lorebook_scan::scan(
        opened.conn(),
        &lorebook_scan::ScanRoot {
            id: 0,
            path: inbox,
            recursive: false,
        },
        &lorebook_scan::ScanOptions::default(),
    )
    .unwrap();
    let book: i64 = opened
        .conn()
        .query_row("SELECT DISTINCT book FROM book_sources", [], |row| {
            row.get(0)
        })
        .unwrap();
    lorebook_scan::import_book(
        opened.conn(),
        book,
        &library_path,
        lorebook_scan::ImportMode::Reference,
    )
    .unwrap();
    drop(opened);

    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands
        .invoke(
            "library.open",
            json!({"path": library_path.to_string_lossy()}),
        )
        .unwrap();
    let out = dir.path().join("converted.txt");
    let converted = commands
        .invoke(
            "builtin.convert",
            json!({"book": book, "format": "txt", "out": out.to_string_lossy()}),
        )
        .unwrap();
    assert_eq!(converted["format"], "txt");
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    assert!(std::fs::read_to_string(&out).unwrap().contains("chapter"));
    assert!(commands
        .invoke(
            "builtin.convert",
            json!({"book": book, "format": "exe", "out": out.to_string_lossy()}),
        )
        .is_err());
}

#[test]
fn epub_split_and_merge_write_reading_epubs() {
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("Library");
    drop(lorebook_calibre::create_library(&library_path).unwrap());
    let inbox = dir.path().join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    epub_with_three_spine_items(&inbox.join("One.epub"));
    epub_with_three_spine_items(&inbox.join("Two.epub"));
    let opened = lorebook_calibre::Library::open(&library_path).unwrap();
    lorebook_scan::scan(
        opened.conn(),
        &lorebook_scan::ScanRoot {
            id: 0,
            path: inbox.clone(),
            recursive: false,
        },
        &lorebook_scan::ScanOptions::default(),
    )
    .unwrap();
    drop(opened);

    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands
        .invoke(
            "library.open",
            json!({ "path": library_path.to_string_lossy() }),
        )
        .unwrap();

    let split_dir = dir.path().join("split");
    let split = commands
        .invoke(
            "builtin.epub_split",
            json!({ "book": 1, "out_dir": split_dir }),
        )
        .unwrap();
    assert_eq!(split["chapters"], 3);
    let files = split["files"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    for file in files {
        let chapters =
            lorebook_extract::epub_chapters(std::path::Path::new(file.as_str().unwrap())).unwrap();
        assert_eq!(chapters.len(), 1);
    }

    let merged = dir.path().join("merged.epub");
    let out = commands
        .invoke(
            "builtin.epub_merge",
            json!({ "books": [1, 2], "out": merged, "title": "Both" }),
        )
        .unwrap();
    assert_eq!(out["chapters"], 6);
    let chapters = lorebook_extract::epub_chapters(&merged).unwrap();
    assert_eq!(chapters.len(), 6);
    assert!(chapters
        .iter()
        .all(|chapter| chapter.html.contains("chapter")));
}

#[test]
fn save_to_disk_renders_a_template_and_refuses_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("Library");
    drop(lorebook_calibre::create_library(&library_path).unwrap());
    let inbox = dir.path().join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    epub_with_three_spine_items(&inbox.join("Dune.epub"));
    let opened = lorebook_calibre::Library::open(&library_path).unwrap();
    lorebook_scan::scan(
        opened.conn(),
        &lorebook_scan::ScanRoot {
            id: 0,
            path: inbox,
            recursive: false,
        },
        &lorebook_scan::ScanOptions::default(),
    )
    .unwrap();
    drop(opened);

    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands
        .invoke(
            "library.open",
            json!({ "path": library_path.to_string_lossy() }),
        )
        .unwrap();
    let dest = dir.path().join("saved");
    let saved = commands
        .invoke(
            "builtin.save_to_disk",
            json!({ "books": [1], "template": "{title}", "dest": dest }),
        )
        .unwrap();
    let files = saved["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let file = std::path::Path::new(files[0].as_str().unwrap());
    assert!(file.exists());
    assert!(file.starts_with(dest.join("Three")));

    let refused = commands
        .invoke(
            "builtin.save_to_disk",
            json!({ "books": [1], "template": "../escape", "dest": dest }),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("unsafe"), "{refused}");

    // An empty template is the send-to-device shape: copy each file to the
    // destination root instead of creating an author/title directory.
    let device = dir.path().join("device");
    let flat = commands
        .invoke(
            "builtin.save_to_disk",
            json!({ "books": [1], "template": "", "dest": device }),
        )
        .unwrap();
    let files = flat["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let file = std::path::Path::new(files[0].as_str().unwrap());
    assert_eq!(file.parent(), Some(device.as_path()));
    assert!(file.exists());
}
