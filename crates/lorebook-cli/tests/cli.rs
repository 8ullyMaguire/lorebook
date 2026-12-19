use std::process::Command;

fn lorebook() -> Command {
    Command::new(env!("CARGO_BIN_EXE_lorebook"))
}

#[test]
fn scan_query_import_and_export_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    let conn = lorebook_calibre::create_library(&library).unwrap();
    drop(conn);
    let inbox = dir.path().join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::write(inbox.join("alpha.epub"), b"not really an epub").unwrap();
    std::fs::write(inbox.join("beta.pdf"), b"%PDF-1.4\n").unwrap();

    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "scan",
            inbox.to_str().unwrap(),
            "--recursive",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["added"], 2);
    assert_eq!(report["errors"].as_array().unwrap().len(), 0);

    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "query",
            "alpha",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let page: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(page["total"], 1);
    assert!(page["books"][0]["title"]
        .as_str()
        .unwrap()
        .contains("alpha"));

    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "import",
            inbox.to_str().unwrap(),
            "--recursive",
            "--mode",
            "reference",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("imported 2 files"));

    let export = dir.path().join("books.json");
    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "export",
            "--out",
            export.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let books: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&export).unwrap()).unwrap();
    assert_eq!(books.as_array().unwrap().len(), 2);
}

#[test]
fn a_bad_search_is_a_failure_not_an_empty_page() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    drop(lorebook_calibre::create_library(&library).unwrap());
    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "query",
            "rating:not-a-number",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("expected a number"));
}

#[test]
fn serve_starts_a_read_only_opds_endpoint_with_device_keys() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    drop(lorebook_calibre::create_library(&library).unwrap());
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reserved.local_addr().unwrap().port();
    drop(reserved);
    let mut child = Command::new(env!("CARGO_BIN_EXE_lorebook"))
        .args([
            "--library",
            library.to_str().unwrap(),
            "serve",
            "--addr",
            &format!("127.0.0.1:{port}"),
            "--device",
            "tester:secret",
        ])
        .spawn()
        .unwrap();

    let mut response = None;
    for _ in 0..100 {
        if let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            let _ = write!(
                stream,
                "GET /opds?key=secret HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            );
            let mut raw = String::new();
            stream.read_to_string(&mut raw).unwrap();
            response = Some(raw);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = child.wait();
    let response = response.expect("server never accepted a connection");
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("<title>Lorebook</title>"));
}

#[test]
fn metadata_export_and_apply_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    let conn = lorebook_calibre::create_library(&library).unwrap();
    conn.execute(
        "INSERT INTO books (title, sort) VALUES ('Original', 'Original')",
        [],
    )
    .unwrap();
    drop(conn);
    let export = dir.path().join("metadata.json");
    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "export",
            "--out",
            export.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let conn = lorebook_calibre::Library::open(&library).unwrap();
    conn.conn()
        .execute("UPDATE books SET title = 'Changed', sort = 'Changed'", [])
        .unwrap();
    drop(conn);

    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "apply-metadata",
            export.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let conn = lorebook_calibre::Library::open(&library).unwrap();
    let title: String = conn
        .conn()
        .query_row("SELECT title FROM books WHERE id = 1", [], |row| row.get(0))
        .unwrap();
    assert_eq!(title, "Original");
}

/// Row 70: the Calibre OPF round trip. Export a book as Calibre's own
/// `metadata.opf`, flatten the row, apply the OPF back, and diff the whole
/// library export before and after — every field, not just the title.
#[test]
fn calibre_opf_export_and_apply_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    let conn = lorebook_calibre::create_library(&library).unwrap();
    conn.execute(
        "INSERT INTO books (title, sort, author_sort, uuid)
         VALUES ('The Long Way', 'Long Way, The', 'Example, Ann & Other, Bob',
                 '57565b11-de46-45e3-9b8a-da86484774d2')",
        [],
    )
    .unwrap();
    let id = conn.last_insert_rowid();
    let edit = lorebook_calibre::BookEdit {
        authors: Some(vec!["Ann Example".into(), "Bob Other".into()]),
        series: Some("Voyages".into()),
        series_index: Some(2.0),
        tags: Some(vec!["sci-fi".into(), "space opera".into()]),
        publisher: Some("Pub House".into()),
        languages: Some(vec!["en".into()]),
        identifiers: Some(vec![
            lorebook_calibre::MetadataIdentifier {
                scheme: "ISBN".into(),
                value: "9781234567890".into(),
            },
            lorebook_calibre::MetadataIdentifier {
                scheme: "AMAZON".into(),
                value: "B00TEST".into(),
            },
        ]),
        comments: Some("<p>A description.</p>".into()),
        ..Default::default()
    };
    lorebook_calibre::update_book_metadata(&conn, id, &edit).unwrap();
    drop(conn);

    let before = dir.path().join("before.json");
    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "export",
            "--out",
            before.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let opf_dir = dir.path().join("opf");
    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "export-opf",
            "--out",
            opf_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let opf_path = opf_dir.join(id.to_string()).join("metadata.opf");
    let xml = std::fs::read_to_string(&opf_path).unwrap();
    assert!(xml.contains("<dc:title>The Long Way</dc:title>"), "{xml}");
    assert!(
        xml.contains("<meta name=\"calibre:series\" content=\"Voyages\"/>"),
        "{xml}"
    );

    // Flatten every metadata link and rename the book: apply-opf must put all
    // of it back, not just the fields it happened to rewrite.
    {
        let conn = lorebook_calibre::Library::open(&library).unwrap();
        for table in [
            "books_authors_link",
            "books_tags_link",
            "books_series_link",
            "books_publishers_link",
            "books_languages_link",
            "identifiers",
            "comments",
        ] {
            conn.conn()
                .execute(&format!("DELETE FROM {table}"), [])
                .unwrap();
        }
        conn.conn()
            .execute(
                "UPDATE books SET title = 'Changed', sort = 'Changed',
                        author_sort = NULL, series_index = 9.0 WHERE id = 1",
                [],
            )
            .unwrap();
    }

    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "apply-opf",
            opf_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let after = dir.path().join("after.json");
    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "export",
            "--out",
            after.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let mut before_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&before).unwrap()).unwrap();
    let mut after_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&after).unwrap()).unwrap();
    for doc in [&mut before_json, &mut after_json] {
        for item in doc.as_array_mut().unwrap() {
            item["metadata"]
                .as_object_mut()
                .unwrap()
                .remove("lastModified");
        }
    }
    assert_eq!(before_json, after_json);
}
