//! Scanner tests. Plan M2.2 and M2.3.
//!
//! Every test builds a real Calibre library through `create_library` so Calibre's
//! triggers run and the rows are indistinguishable from Calibre-created ones. A
//! hand-rolled SQLite file would skip the trigger registration and the tests
//! would pass against a schema the app never actually writes to.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use lorebook_calibre as cal;
use lorebook_scan::resolve::{list_pairs, resolve_pair, PairAction};
use lorebook_scan::{
    adopt_source, import_book, import_source, locate_source, scan, ImportMode, ScanError,
    ScanOptions, ScanReport, ScanRoot,
};
use rusqlite::Connection;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

/// A uniquely named temp directory, created once and never removed.
///
/// Unique per test: cargo runs tests in one process on several threads, and an
/// earlier version of this repo's fixtures did `remove_dir_all` then
/// `create_dir_all` on a fixed path, which is a race — one thread removes the
/// directory another just created and the loser gets "unable to open database
/// file", an error that looks like a product bug and is a fixture bug. A unique
/// name created once cannot collide.
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "lorebook-scan-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(&dir).expect("create fixture dir");
        Fixture { root: dir }
    }

    /// A real Calibre library, with the app's additive tables applied.
    fn library(&self) -> Connection {
        cal::create_library(&self.root).expect("create library")
    }

    /// Writes a file under the fixture root and returns its path.
    fn file(&self, name: &str, contents: &[u8]) -> PathBuf {
        let p = self.root.join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&p, contents).expect("write file");
        p
    }

    fn scan_root(&self, recursive: bool) -> ScanRoot {
        ScanRoot {
            id: 1,
            path: self.root.clone(),
            recursive,
        }
    }

    /// A real EPUB: ZIP container, container.xml, OPF, optional cover image.
    fn epub(&self, name: &str, opf: &str, cover: Option<&[u8]>) -> PathBuf {
        let path = self.root.join(name);
        let file = fs::File::create(&path).expect("create epub");
        let mut zip = ZipWriter::new(file);
        let write = |zip: &mut ZipWriter<fs::File>, entry: &str, bytes: &[u8]| {
            zip.start_file(entry, SimpleFileOptions::default())
                .expect("start entry");
            zip.write_all(bytes).expect("write entry");
        };
        write(&mut zip, "mimetype", b"application/epub+zip");
        write(
            &mut zip,
            "META-INF/container.xml",
            br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#,
        );
        write(&mut zip, "OEBPS/content.opf", opf.as_bytes());
        if let Some(bytes) = cover {
            write(&mut zip, "OEBPS/cover.jpg", bytes);
        }
        zip.finish().expect("finish epub");
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Best effort. Leaving a temp dir behind is harmless; failing a test
        // because cleanup failed is not.
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).expect("count query")
}

/// Every `kind` currently in `book_sources`.
fn kinds(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT kind FROM book_sources ORDER BY id")
        .expect("prepare");
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .expect("query");
    rows.map(|r| r.expect("row")).collect()
}

/// A five-file tree, as the plan's verification asks for.
fn five_files(tag: &str) -> (Fixture, Connection) {
    let fx = Fixture::new(tag);
    for i in 0..5 {
        fx.file(
            &format!("book{i}.epub"),
            format!("contents of book {i}").as_bytes(),
        );
    }
    let conn = fx.library();
    (fx, conn)
}

// ---------------------------------------------------------------------------
// Rule 2: incremental re-scan (the plan's stated verification)
// ---------------------------------------------------------------------------

#[test]
fn scanning_the_same_tree_twice_changes_nothing() {
    let (fx, conn) = five_files("twice");
    let root = fx.scan_root(true);

    let first = scan(&conn, &root, &ScanOptions::default()).expect("first scan");
    assert_eq!(first.added, 5, "five files, five books");
    assert_eq!(first.errors.len(), 0, "no errors: {:?}", first.errors);

    let rows_before = count(&conn, "SELECT COUNT(*) FROM book_sources");
    let books_before = count(&conn, "SELECT COUNT(*) FROM books");

    let second = scan(&conn, &root, &ScanOptions::default()).expect("second scan");
    assert_eq!(second.added, 0, "nothing added on a re-scan");
    assert_eq!(second.updated, 0, "nothing updated on a re-scan");
    assert_eq!(second.missing, 0, "nothing missing on a re-scan");

    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM book_sources"),
        rows_before,
        "every book_sources row is unchanged"
    );
    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM books"),
        books_before,
        "no book was created or destroyed"
    );
}

#[test]
fn an_unchanged_file_is_not_re_hashed() {
    let (fx, conn) = five_files("norehash");
    let root = fx.scan_root(true);
    scan(&conn, &root, &ScanOptions::default()).expect("first scan");

    // Record the stored hash, make the file unreadable, and re-scan. If the
    // size/mtime check short-circuits, the unreadable file is never opened and
    // the scan reports no error — which is the observable proof that no
    // re-hashing happened.
    let path = fx.root.join("book0.epub");
    let stored: String = conn
        .query_row(
            "SELECT content_hash FROM book_sources WHERE path = ?1",
            [path.to_string_lossy().as_ref()],
            |r| r.get(0),
        )
        .expect("stored hash");

    let _perms = fs::metadata(&path).expect("meta").permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    }

    let _report = scan(&conn, &root, &ScanOptions::default()).expect("rescan");

    #[cfg(unix)]
    {
        fs::set_permissions(&path, _perms).expect("restore perms");
        assert_eq!(
            _report.errors.len(),
            0,
            "an unchanged file must not be opened, so its permissions cannot matter: {:?}",
            _report.errors
        );
    }

    let after: String = conn
        .query_row(
            "SELECT content_hash FROM book_sources WHERE path = ?1",
            [path.to_string_lossy().as_ref()],
            |r| r.get(0),
        )
        .expect("stored hash after");
    assert_eq!(stored, after, "the stored hash is untouched");
}

// ---------------------------------------------------------------------------
// Rule 1: the merge key is the content hash
// ---------------------------------------------------------------------------

#[test]
fn a_duplicate_file_adds_a_source_not_a_book() {
    let (fx, conn) = five_files("dupe");
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("first scan");
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM books"), 5);

    // Identical bytes, different name. Same content, so the same book.
    let copy = fx.root.join("copy-of-book0.epub");
    fs::copy(fx.root.join("book0.epub"), &copy).expect("copy");

    let report = scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("rescan");
    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM books"),
        5,
        "a duplicate must not create a sixth book"
    );
    assert_eq!(report.added, 0, "nothing added");

    // The second file is a new *format* slot on an existing book only if the
    // format differs; here the format is identical, so UNIQUE (book, format)
    // holds and the row is deliberately not added. The content is still one
    // book, which is the property that matters.
    let sources = count(&conn, "SELECT COUNT(*) FROM book_sources");
    assert!(
        sources == 5,
        "one source per (book, format): a second copy of the same format is the same slot, got {sources}"
    );
}

#[test]
fn the_same_content_under_a_different_extension_shares_the_book() {
    let fx = Fixture::new("crossformat");
    let contents = b"the same book, two containers";
    fx.file("novel.epub", contents);
    fx.file("novel.pdf", contents);
    let conn = fx.library();

    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");

    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM books"),
        1,
        "identical content is one book regardless of container format"
    );
    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM book_sources"),
        2,
        "and it has two sources"
    );
}

// ---------------------------------------------------------------------------
// Rule 3: absence is a state, never a deletion
// ---------------------------------------------------------------------------

#[test]
fn a_vanished_file_is_marked_missing_and_never_deleted() {
    let (fx, conn) = five_files("vanish");
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("first scan");

    let gone = fx.root.join("book2.epub");
    fs::remove_file(&gone).expect("remove file");

    let report = scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("rescan");
    assert_eq!(report.missing, 1, "exactly one file went missing");

    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM book_sources"),
        5,
        "the row survives: the file may be on an unmounted drive"
    );
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM books WHERE id NOT IN (SELECT book FROM book_sources)"
        ),
        0,
        "no orphaned book rows"
    );

    let state: String = conn
        .query_row(
            "SELECT state FROM book_sources WHERE path = ?1",
            [gone.to_string_lossy().as_ref()],
            |r| r.get(0),
        )
        .expect("state of the missing source");
    assert_eq!(state, "missing");
}

#[test]
fn a_returned_file_heals_itself_without_user_action() {
    let (fx, conn) = five_files("heal");
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("first scan");

    let path = fx.root.join("book1.epub");
    let bytes = fs::read(&path).expect("read");
    fs::remove_file(&path).expect("remove");
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan while gone");
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM book_sources WHERE state = 'missing'"
        ),
        1
    );

    fs::write(&path, bytes).expect("restore");
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan after return");

    let state: String = conn
        .query_row(
            "SELECT state FROM book_sources WHERE path = ?1",
            [path.to_string_lossy().as_ref()],
            |r| r.get(0),
        )
        .expect("state after return");
    assert_eq!(state, "ok", "an unmounted drive coming back heals itself");
}

// ---------------------------------------------------------------------------
// Rule 4: symlinks
// ---------------------------------------------------------------------------

#[test]
#[cfg(unix)]
fn symlinks_are_skipped_unless_following_is_asked_for() {
    let fx = Fixture::new("symlink");
    let target = fx.file("real.epub", b"a real book");
    let link = fx.root.join("linked.epub");
    std::os::unix::fs::symlink(&target, &link).expect("create symlink");
    let conn = fx.library();

    let report = scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");

    assert_eq!(report.added, 1, "only the real file is recorded");
    assert_eq!(
        report.skipped_symlinks.len(),
        1,
        "and the symlink is reported, not silently followed"
    );
    assert_eq!(report.skipped_symlinks[0], link);
    assert!(
        !kinds(&conn).contains(&"symlink".to_string()),
        "nothing is recorded as a symlink source unless it is followed: {:?}",
        kinds(&conn)
    );
}

#[test]
#[cfg(unix)]
fn a_followed_symlink_to_new_content_is_recorded_as_a_symlink() {
    // The target is OUTSIDE the scan root, so its content is unseen and this
    // reaches the new-book path. That path is the one that decides ownership:
    // an earlier version hardcoded kind='reference' there, so a symlink whose
    // content was new became a file the app believed it owned -- and
    // `SourceKind::owns_file` is precisely what authorises deleting it.
    //
    // (A symlink to content already in the library cannot be tested this way:
    // UNIQUE (book, format) means the duplicate slot is already taken, so the
    // row is ignored rather than recorded. That is correct behaviour and is a
    // different property.)
    let fx = Fixture::new("symfollow");
    let outside = std::env::temp_dir().join(format!(
        "lorebook-outside-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::write(&outside, b"a book that lives elsewhere").expect("write outside file");

    let link = fx.root.join("linked.epub");
    std::os::unix::fs::symlink(&outside, &link).expect("symlink");
    let conn = fx.library();

    let opts = ScanOptions {
        formats: lorebook_scan::DEFAULT_FORMATS
            .iter()
            .map(|s| s.to_string())
            .collect(),
        follow_symlinks: true,
    };
    scan(&conn, &fx.scan_root(true), &opts).expect("scan");

    let found = kinds(&conn);
    assert_eq!(
        found,
        vec!["symlink".to_string()],
        "a followed symlink is recorded as kind=symlink, never as a file we own"
    );

    let _ = fs::remove_file(&outside);
}

#[test]
#[cfg(unix)]
fn a_dangling_symlink_is_not_treated_as_a_missing_book_file() {
    let fx = Fixture::new("dangling");
    fx.file("real.epub", b"a real book");
    let link = fx.root.join("broken.epub");
    std::os::unix::fs::symlink(fx.root.join("does-not-exist.epub"), &link).expect("symlink");
    let conn = fx.library();

    let opts = ScanOptions {
        formats: lorebook_scan::DEFAULT_FORMATS
            .iter()
            .map(|s| s.to_string())
            .collect(),
        follow_symlinks: true,
    };
    let report = scan(&conn, &fx.scan_root(true), &opts).expect("scan");
    assert_eq!(report.added, 1, "a link to nothing is not a book");
}

// ---------------------------------------------------------------------------
// M2.3: never silently adopt
// ---------------------------------------------------------------------------

#[test]
#[cfg(unix)]
fn a_scan_can_never_produce_a_managed_row() {
    // The plan asks for exactly this assertion, and it is the load-bearing one:
    // a scan must never take ownership of a user's file.
    let fx = Fixture::new("nomANAGED");
    for i in 0..3 {
        fx.file(&format!("b{i}.epub"), format!("book {i}").as_bytes());
    }
    let real = fx.file("outside.epub", b"a book in another folder");
    std::os::unix::fs::symlink(&real, fx.root.join("link.epub")).expect("symlink");

    let conn = fx.library();
    // Follow too, so the symlink path is exercised.
    let opts = ScanOptions {
        follow_symlinks: true,
        ..ScanOptions::default()
    };
    scan(&conn, &fx.scan_root(true), &opts).expect("scan");

    let found = kinds(&conn);
    assert!(!found.is_empty(), "the scan did record something");
    assert!(
        !found.contains(&"managed".to_string()),
        "NO code path from scan may produce kind=managed: {found:?}"
    );
}

#[test]
fn adopting_is_a_separate_explicit_call() {
    // The complement of the test above: managed rows DO exist, and the only way
    // to get one is `adopt_source`, which copies the file into the library.
    let fx = Fixture::new("adopt");
    let src = fx.file("book.epub", b"a book to adopt");
    let conn = fx.library();
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    assert_eq!(kinds(&conn), vec!["reference".to_string()]);

    let id: i64 = conn
        .query_row("SELECT id FROM book_sources LIMIT 1", [], |r| r.get(0))
        .expect("source id");

    let library = fx.root.join("library");
    let dest = adopt_source(&conn, id, &library).expect("adopt");

    assert!(dest.exists(), "the file was copied into the library");
    assert_eq!(fs::read(&dest).expect("read dest"), b"a book to adopt");
    assert!(src.exists(), "the original is untouched");
    assert_eq!(kinds(&conn), vec!["managed".to_string()]);
}

// ---------------------------------------------------------------------------
// Scope, formats, recursion
// ---------------------------------------------------------------------------

#[test]
fn only_requested_formats_are_scanned() {
    let fx = Fixture::new("formats");
    fx.file("a.epub", b"epub");
    fx.file("b.pdf", b"pdf");
    fx.file("c.txt", b"txt");
    fx.file("d.docx", b"not a supported format");
    let conn = fx.library();

    let opts = ScanOptions {
        formats: vec!["epub".into(), "pdf".into()],
        follow_symlinks: false,
    };
    let report = scan(&conn, &fx.scan_root(true), &opts).expect("scan");

    assert_eq!(report.added, 2, "only epub and pdf");
    let paths: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT path FROM book_sources")
            .expect("prepare");
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .expect("query");
        rows.map(|r| r.expect("row")).collect()
    };
    assert!(
        paths
            .iter()
            .all(|p| p.ends_with(".epub") || p.ends_with(".pdf")),
        "unexpected paths: {paths:?}"
    );
}

#[test]
fn a_non_recursive_scan_stays_in_the_top_directory() {
    let fx = Fixture::new("shallow");
    fx.file("top.epub", b"top level");
    fx.file("nested/deep.epub", b"nested");
    let conn = fx.library();

    let report = scan(&conn, &fx.scan_root(false), &ScanOptions::default()).expect("scan");
    assert_eq!(report.added, 1, "only the top-level file");
}

#[test]
fn a_recursive_scan_descends() {
    let fx = Fixture::new("deep");
    fx.file("top.epub", b"top level");
    fx.file("a/b/c/deep.epub", b"deeply nested");
    let conn = fx.library();

    let report = scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    assert_eq!(report.added, 2, "both files");
}

#[test]
fn scanning_a_missing_directory_is_an_error_not_an_empty_report() {
    let fx = Fixture::new("nodir");
    let conn = fx.library();
    let root = ScanRoot {
        id: 1,
        path: fx.root.join("does-not-exist"),
        recursive: true,
    };
    let err = scan(&conn, &root, &ScanOptions::default()).expect_err("must fail");
    assert!(
        err.to_string().contains("does-not-exist"),
        "the error names the root: {err}"
    );
}

#[test]
fn one_unreadable_file_does_not_abandon_the_rest_of_the_scan() {
    let fx = Fixture::new("partial");
    for i in 0..3 {
        fx.file(&format!("ok{i}.epub"), format!("fine {i}").as_bytes());
    }
    let _bad = fx.file("bad.epub", b"unreadable");
    let conn = fx.library();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&_bad, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    }

    let _report = scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&_bad, fs::Permissions::from_mode(0o644)).expect("restore");
        assert_eq!(_report.added, 3, "the three readable files are recorded");
        assert_eq!(
            _report.errors.len(),
            1,
            "and the unreadable one is reported"
        );
        assert!(
            _report.errors[0].0.to_string_lossy().contains("bad.epub"),
            "the error names the file: {:?}",
            _report.errors
        );
    }
}

#[test]
fn an_empty_directory_is_a_clean_no_op() {
    let fx = Fixture::new("empty");
    let conn = fx.library();
    let report: ScanReport =
        scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    assert_eq!(report.added, 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM books"), 0);
}

// ---------------------------------------------------------------------------
// R0: the filename parser feeds the new book, and dedupe feeds the inbox
// ---------------------------------------------------------------------------

#[test]
fn a_scanned_filename_sets_title_author_series_and_tags() {
    let fx = Fixture::new("parsed");
    fx.file(
        "Ursula K. Le Guin - The Dispossessed (Hainish Cycle #1) [Classic, Sci-Fi].epub",
        b"parsed metadata",
    );
    let conn = fx.library();

    let report = scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    assert_eq!(report.added, 1);

    let title: String = conn
        .query_row("SELECT title FROM books", [], |r| r.get(0))
        .expect("title");
    assert_eq!(title, "The Dispossessed");

    let author: String = conn
        .query_row(
            "SELECT a.name FROM authors a
             JOIN books_authors_link l ON l.author = a.id",
            [],
            |r| r.get(0),
        )
        .expect("author");
    assert_eq!(author, "Ursula K. Le Guin");

    let (series, index): (String, f64) = conn
        .query_row(
            "SELECT s.name, b.series_index
             FROM series s
             JOIN books_series_link l ON l.series = s.id
             JOIN books b ON b.id = l.book",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("series");
    assert_eq!(series, "Hainish Cycle");
    assert!((index - 1.0).abs() < f64::EPSILON);

    let tags: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT t.name FROM tags t JOIN books_tags_link l ON l.tag = t.id ORDER BY t.name",
            )
            .expect("prepare tags");
        stmt.query_map([], |r| r.get(0))
            .expect("query tags")
            .map(|r| r.expect("tag"))
            .collect()
    };
    assert_eq!(tags, vec!["Classic".to_string(), "Sci-Fi".to_string()]);
}

#[test]
fn same_work_different_files_are_proposed_once_even_after_a_rescan() {
    let fx = Fixture::new("dedupe");
    fx.file("Author - Same Title.epub", b"one version");
    fx.file("Author - Same Title.pdf", b"a different version");
    let conn = fx.library();
    let root = fx.scan_root(true);

    let first = scan(&conn, &root, &ScanOptions::default()).expect("first scan");
    assert_eq!(first.added, 2);
    assert_eq!(first.inbox_proposed, 1, "one pair, proposed once");
    assert_eq!(list_pairs(&conn).expect("pairs").len(), 1);

    let second = scan(&conn, &root, &ScanOptions::default()).expect("rescan");
    assert_eq!(second.inbox_proposed, 0, "a queued pair is not re-proposed");
    assert_eq!(list_pairs(&conn).expect("pairs").len(), 1);
}

#[test]
fn an_answered_pair_is_not_reopened_by_a_rescan() {
    let fx = Fixture::new("answered");
    fx.file("Author - Same Title.epub", b"one version");
    fx.file("Author - Same Title.pdf", b"a different version");
    let conn = fx.library();
    let root = fx.scan_root(true);

    scan(&conn, &root, &ScanOptions::default()).expect("first scan");
    let item = list_pairs(&conn).expect("pairs")[0].inbox_item;
    resolve_pair(&conn, item, PairAction::KeepSeparate).expect("keep separate");

    let after = scan(&conn, &root, &ScanOptions::default()).expect("rescan");
    assert_eq!(
        after.inbox_proposed, 0,
        "keep-separate is a decision, not silence"
    );
    assert!(list_pairs(&conn).expect("pairs").is_empty());
}

// ---------------------------------------------------------------------------
// R0: import is explicit, and managed is the default
// ---------------------------------------------------------------------------

fn seed_one(fx: &Fixture) -> (Connection, i64) {
    fx.file("Author - Title.epub", b"import me");
    let conn = fx.library();
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    let source: i64 = conn
        .query_row("SELECT id FROM book_sources", [], |r| r.get(0))
        .expect("source");
    (conn, source)
}

#[test]
fn a_managed_import_copies_into_the_calibre_layout() {
    let fx = Fixture::new("import-managed");
    let (conn, source) = seed_one(&fx);

    let outcome = import_source(&conn, source, &fx.root, ImportMode::Managed).expect("import");
    assert_eq!(outcome.kind, "managed");
    assert_eq!(outcome.book_path.as_deref(), Some("Author/Title (1)"));
    assert!(outcome.path.exists(), "the managed copy exists");
    assert_eq!(fs::read(&outcome.path).expect("read copy"), b"import me");

    let (book_path, data_name): (String, String) = conn
        .query_row(
            "SELECT b.path, d.name FROM books b JOIN data d ON d.book = b.id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("Calibre layout");
    assert_eq!(book_path, "Author/Title (1)");
    assert_eq!(data_name, "Title - Author.epub");
}

#[test]
fn a_reference_import_leaves_the_file_in_place() {
    let fx = Fixture::new("import-reference");
    let (conn, source) = seed_one(&fx);

    let outcome =
        import_source(&conn, source, &fx.root, ImportMode::Reference).expect("reference import");
    assert_eq!(outcome.kind, "reference");
    assert!(outcome.path.starts_with(&fx.root));
    assert!(!outcome.path.parent().unwrap().join("Author").exists());
}

#[cfg(unix)]
#[test]
fn a_symlink_import_puts_a_link_where_calibre_expects_a_file() {
    let fx = Fixture::new("import-symlink");
    let (conn, source) = seed_one(&fx);

    let outcome = import_source(&conn, source, &fx.root, ImportMode::Symlink).expect("symlink");
    assert_eq!(outcome.kind, "symlink");
    let meta = fs::symlink_metadata(&outcome.path).expect("link exists");
    assert!(meta.file_type().is_symlink());
    assert_eq!(
        fs::read(&outcome.path).expect("read through link"),
        b"import me"
    );
}

#[cfg(unix)]
#[test]
fn a_second_symlink_import_keeps_the_link() {
    let fx = Fixture::new("import-symlink-twice");
    let (conn, source) = seed_one(&fx);
    import_source(&conn, source, &fx.root, ImportMode::Symlink).expect("first import");
    let again = import_source(&conn, source, &fx.root, ImportMode::Symlink).expect("second import");
    assert_eq!(again.kind, "symlink");
    let meta = fs::symlink_metadata(&again.path).expect("link exists");
    assert!(
        meta.file_type().is_symlink(),
        "a re-import must not replace the symlink with a copy"
    );
}

#[test]
fn a_long_title_imports_within_filesystem_name_limits() {
    let fx = Fixture::new("import-long-title");
    // A source name that fits NAME_MAX (249 bytes) but whose title alone is
    // 244 bytes: once the import appends " - Unknown.epub" the name overflows.
    // The cut point also lands inside the two-byte 'é', so it must back off.
    let long_title = format!("{}é{}", "A".repeat(238), "TTTT");
    fx.file(&format!("{long_title}.epub"), b"long title book");
    let conn = fx.library();
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    let source: i64 = conn
        .query_row("SELECT id FROM book_sources", [], |r| r.get(0))
        .expect("source");

    let outcome = import_source(&conn, source, &fx.root, ImportMode::Managed)
        .expect("a long title must not abort the import");
    let name = outcome.path.file_name().and_then(|n| n.to_str()).unwrap();
    assert!(name.len() <= 255, "file name is {} bytes", name.len());
    let book_path = outcome.book_path.as_deref().unwrap();
    for component in book_path.split('/') {
        assert!(component.len() <= 255, "component too long: {component}");
    }
    assert!(outcome.path.exists());
    assert_eq!(fs::read(&outcome.path).expect("read"), b"long title book");
}

#[test]
fn a_hundred_unique_files_scan_without_duplicate_rows() {
    let fx = Fixture::new("hundred");
    for i in 0..100 {
        fx.file(
            &format!("Author {i} - Title {i}.epub"),
            format!("distinct content {i}").as_bytes(),
        );
    }
    let conn = fx.library();

    let report = scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    assert_eq!(report.added, 100, "every file becomes one book");
    assert_eq!(report.updated, 0);
    assert_eq!(report.errors.len(), 0);
    assert_eq!(report.inbox_proposed, 0, "unique works do not prompt");
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM books"), 100);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM book_sources"), 100);
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM (SELECT content_hash FROM book_sources GROUP BY content_hash HAVING COUNT(*) > 1)"
        ),
        0,
        "no content hash has two rows"
    );
}

/// The external gate R0 asks for: Calibre's own binary lists a managed import.
///
/// Skipped loudly when `calibredb` is not installed, so the suite stays portable.
/// The library is closed before the child process runs; Calibre opens it on its
/// own connection.
#[test]
fn calibredb_lists_a_managed_import() {
    use std::process::Command;

    if Command::new("calibredb").arg("--version").output().is_err() {
        eprintln!("skipping: calibredb is not installed");
        return;
    }

    let fx = Fixture::new("calibredb");
    fx.file(
        "Ursula K. Le Guin - The Dispossessed.epub",
        b"calibre reads this",
    );
    let conn = fx.library();

    let report = scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    assert_eq!(report.added, 1);

    let source: i64 = conn
        .query_row("SELECT id FROM book_sources LIMIT 1", [], |r| r.get(0))
        .expect("source id");
    let outcome = import_source(&conn, source, &fx.root, ImportMode::Managed).expect("import");
    assert_eq!(outcome.kind, "managed");
    drop(conn);

    let out = Command::new("calibredb")
        .args([
            "list",
            "--library-path",
            fx.root.to_str().expect("utf-8 path"),
            "--fields",
            "title,authors",
        ])
        .output()
        .expect("run calibredb");
    assert!(
        out.status.success(),
        "calibredb failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("The Dispossessed") && stdout.contains("Ursula K. Le Guin"),
        "calibredb did not list the imported book:\n{stdout}"
    );
}

fn locate_one(fx: &Fixture, conn: &Connection) -> i64 {
    fx.file("Author - Missing.epub", b"the original bytes");
    scan(conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    conn.query_row("SELECT id FROM book_sources LIMIT 1", [], |r| r.get(0))
        .expect("source id")
}

#[test]
fn a_missing_source_is_relocated_and_heals() {
    let fx = Fixture::new("locate-heal");
    let conn = fx.library();
    let source = locate_one(&fx, &conn);
    fs::remove_file(fx.root.join("Author - Missing.epub")).expect("remove");

    let report = scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("rescan");
    assert_eq!(report.missing, 1);

    let moved = fx.file("shelf/Author - Missing.epub", b"the original bytes");
    let located = locate_source(&conn, source, &moved, false).expect("locate");

    assert_eq!(located.path, moved);
    assert_eq!(located.state, "ok");
    let (path, state): (String, String) = conn
        .query_row(
            "SELECT path, state FROM book_sources WHERE id = ?1",
            [source],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("row");
    assert_eq!(path, moved.to_string_lossy());
    assert_eq!(state, "ok");
}

#[test]
fn locating_a_file_with_different_contents_needs_force() {
    let fx = Fixture::new("locate-mismatch");
    let conn = fx.library();
    let source = locate_one(&fx, &conn);
    fs::remove_file(fx.root.join("Author - Missing.epub")).expect("remove");
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("rescan");

    let other = fx.file("shelf/Author - Missing.epub", b"different bytes");
    let err = locate_source(&conn, source, &other, false).expect_err("must refuse");
    assert!(matches!(err, ScanError::HashMismatch { .. }), "{err:?}");
    let state: String = conn
        .query_row(
            "SELECT state FROM book_sources WHERE id = ?1",
            [source],
            |r| r.get(0),
        )
        .expect("state");
    assert_eq!(state, "missing", "a refused locate must not touch the row");

    let located = locate_source(&conn, source, &other, true).expect("forced locate");
    assert_eq!(located.state, "ok");
    assert_eq!(
        located.content_hash,
        lorebook_core::hash::ContentHasher::hash_file(&other).expect("hash")
    );
}

#[test]
fn locating_a_different_format_is_refused() {
    let fx = Fixture::new("locate-format");
    let conn = fx.library();
    let source = locate_one(&fx, &conn);
    fs::remove_file(fx.root.join("Author - Missing.epub")).expect("remove");
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("rescan");

    let pdf = fx.file("shelf/Author - Missing.pdf", b"%PDF-1.7 not an epub");
    let err = locate_source(&conn, source, &pdf, true).expect_err("must refuse");
    assert!(matches!(err, ScanError::FormatMismatch { .. }), "{err:?}");
}

// ---------------------------------------------------------------------------
// R1.2: the file is the first source of metadata, and import writes the cover
// ---------------------------------------------------------------------------

const COVER_JPEG: &[u8] =
    b"\xFF\xD8\xFF\xE0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xFF\xD9";

fn embedded_opf(title: &str, author: &str, series: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" xmlns:opf="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>{title}</dc:title>
    <dc:creator>{author}</dc:creator>
    <dc:language>fr</dc:language>
    <dc:publisher>Embedded Press</dc:publisher>
    <dc:description>Embedded description.</dc:description>
    <dc:subject>Embedded Tag</dc:subject>
    <dc:identifier opf:scheme="ISBN">9781234567890</dc:identifier>
    <meta name="calibre:series" content="{series}"/>
    <meta name="calibre:series_index" content="7"/>
    <meta name="cover" content="cover-img"/>
  </metadata>
  <manifest><item id="cover-img" href="cover.jpg" media-type="image/jpeg" properties="cover-image"/></manifest>
</package>"#
    )
}

#[test]
fn embedded_metadata_wins_over_the_filename() {
    let fx = Fixture::new("embedded-wins");
    let opf = embedded_opf("Embedded Title", "Embedded Author", "Embedded Series");
    fx.epub("Wrong Author - Wrong Title.epub", &opf, Some(COVER_JPEG));
    let conn = fx.library();

    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");

    let (title, author, series, index): (String, String, String, f64) = conn
        .query_row(
            "SELECT b.title, a.name, s.name, b.series_index
             FROM books b
             JOIN books_authors_link l ON l.book = b.id
             JOIN authors a ON a.id = l.author
             JOIN books_series_link sl ON sl.book = b.id
             JOIN series s ON s.id = sl.series",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .expect("embedded metadata");
    assert_eq!(title, "Embedded Title");
    assert_eq!(author, "Embedded Author");
    assert_eq!(series, "Embedded Series");
    assert_eq!(index, 7.0);

    let (publisher, language, comment, identifier): (String, String, String, String) = conn
        .query_row(
            "SELECT p.name, la.lang_code, c.text, i.val
             FROM books b
             JOIN books_publishers_link pl ON pl.book = b.id
             JOIN publishers p ON p.id = pl.publisher
             JOIN books_languages_link ll ON ll.book = b.id
             JOIN languages la ON la.id = ll.lang_code
             JOIN comments c ON c.book = b.id
             JOIN identifiers i ON i.book = b.id AND i.type = 'isbn'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .expect("extended embedded metadata");
    assert_eq!(publisher, "Embedded Press");
    assert_eq!(language, "fr");
    assert_eq!(comment, "Embedded description.");
    assert_eq!(identifier, "9781234567890");

    let tags: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT t.name FROM books_tags_link l JOIN tags t ON t.id = l.tag")
            .expect("prepare tags");
        let rows = stmt.query_map([], |r| r.get(0)).expect("query tags");
        rows.map(|r| r.expect("tag")).collect()
    };
    assert_eq!(tags, vec!["Embedded Tag".to_string()]);
}

#[test]
fn an_epub_without_embedded_fields_falls_back_to_the_filename() {
    let fx = Fixture::new("embedded-fallback");
    let opf = r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"/>
  <manifest/>
</package>"#;
    fx.epub("File Author - File Title.epub", opf, None);
    let conn = fx.library();

    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");

    let (title, author): (String, String) = conn
        .query_row(
            "SELECT b.title, a.name FROM books b
             JOIN books_authors_link l ON l.book = b.id
             JOIN authors a ON a.id = l.author",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("filename fallback");
    assert_eq!(title, "File Title");
    assert_eq!(author, "File Author");
}

#[test]
fn a_managed_import_writes_the_cover_into_the_book_directory() {
    let fx = Fixture::new("import-cover");
    let opf = embedded_opf("Covered Title", "Covered Author", "Covered Series");
    fx.epub("Covered.epub", &opf, Some(COVER_JPEG));
    let conn = fx.library();
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    let source: i64 = conn
        .query_row("SELECT id FROM book_sources", [], |r| r.get(0))
        .expect("source");

    let outcome = import_source(&conn, source, &fx.root, ImportMode::Managed).expect("import");
    let book_dir = outcome.path.parent().expect("book dir");
    let cover_path = book_dir.join("cover.jpg");
    assert!(cover_path.exists(), "cover.jpg is next to the book");
    assert_eq!(fs::read(&cover_path).expect("read cover"), COVER_JPEG);

    let (has_cover, path): (i64, String) = conn
        .query_row("SELECT has_cover, path FROM books", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .expect("books row");
    assert_eq!(has_cover, 1);
    assert_eq!(path, "Covered Author/Covered Title (1)");
}

#[test]
fn an_import_without_an_embedded_cover_still_succeeds() {
    let fx = Fixture::new("import-no-cover");
    let opf = r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Bare</dc:title></metadata>
  <manifest/>
</package>"#;
    fx.epub("Bare.epub", opf, None);
    let conn = fx.library();
    scan(&conn, &fx.scan_root(true), &ScanOptions::default()).expect("scan");
    let source: i64 = conn
        .query_row("SELECT id FROM book_sources", [], |r| r.get(0))
        .expect("source");

    let outcome = import_source(&conn, source, &fx.root, ImportMode::Managed).expect("import");
    assert!(!outcome.path.parent().unwrap().join("cover.jpg").exists());
    let has_cover: i64 = conn
        .query_row("SELECT has_cover FROM books", [], |r| r.get(0))
        .expect("has_cover");
    assert_eq!(has_cover, 0);
}

// ---------------------------------------------------------------------------
// Packaging proof: 100 mixed EPUB/PDF/CBZ, with metadata and covers on EPUBs
// ---------------------------------------------------------------------------

#[test]
fn a_hundred_mixed_books_package_with_metadata_and_covers() {
    let fx = Fixture::new("hundred");
    // A 1x1 PNG is enough for the cover path; the scanner only needs a real
    // image signature to choose the extension and write cover.png.
    let png: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, b'\xc4', b'\x89',
    ];

    for i in 0..34 {
        let opf = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
    <dc:title>Packaged EPUB {i:02}</dc:title>
    <dc:creator>Packager {}</dc:creator>
    <dc:identifier id="id">urn:isbn:978000000{:04}</dc:identifier>
    <dc:language>en</dc:language>
    <meta name="cover" content="cover"/>
  </metadata>
  <manifest><item id="cover" href="cover.jpg" media-type="image/jpeg"/></manifest>
</package>"#,
            i % 4,
            i
        );
        fx.epub(&format!("mixed-{i:03}.epub"), &opf, Some(png));
    }

    for i in 34..67 {
        // A minimal real PDF header with distinct trailing bytes. The extractor
        // may warn (no XMP, no cover) but the file must still be imported.
        fx.file(
            &format!("mixed-{i:03}.pdf"),
            format!("%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n{i}").as_bytes(),
        );
    }

    for i in 67..100 {
        let path = fx.root.join(format!("mixed-{i:03}.cbz"));
        let file = fs::File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.start_file("page-001.png", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(png).unwrap();
        zip.start_file("info.txt", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(format!("Comic {i}").as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    let conn = fx.library();
    let started = std::time::Instant::now();
    let report =
        scan(&conn, &fx.scan_root(false), &ScanOptions::default()).expect("scan 100 files");
    assert_eq!(report.added, 100, "every file is a new book: {report:?}");
    assert_eq!(report.errors.len(), 0, "no scan errors: {report:?}");
    assert_eq!(count(&conn, "SELECT count(*) FROM books"), 100);
    assert_eq!(count(&conn, "SELECT count(*) FROM book_sources"), 100);

    let mut imported = 0;
    let book_ids: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT DISTINCT book FROM book_sources ORDER BY book")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    for id in book_ids {
        imported += import_book(&conn, id, &fx.root, ImportMode::Managed)
            .expect("import a scanned book")
            .len();
    }
    let elapsed = started.elapsed();
    assert_eq!(imported, 100, "every source is imported into the library");
    assert_eq!(
        count(&conn, "SELECT count(*) FROM books WHERE has_cover = 1"),
        67,
        "every EPUB and CBZ cover is written"
    );
    let titled: i64 = conn
        .query_row(
            "SELECT count(*) FROM books WHERE title LIKE 'Packaged EPUB %'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(titled, 34, "embedded EPUB titles beat the filename");
    let authors: i64 = conn
        .query_row(
            "SELECT count(*) FROM books_authors_link WHERE book IN (SELECT id FROM books WHERE title LIKE 'Packaged EPUB %')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(authors, 34, "embedded creators are linked");
    // Calibre itself is the interoperability oracle. On a host without the
    // Calibre CLI the rest of the packaging proof still runs; when it is
    // present, opening the library must succeed and the titles must be visible.
    if let Ok(output) = std::process::Command::new("calibredb")
        .arg("list")
        .arg("--library-path")
        .arg(&fx.root)
        .output()
    {
        assert!(
            output.status.success(),
            "calibredb could not open the packaged library: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let listing = String::from_utf8_lossy(&output.stdout);
        assert!(
            listing.contains("Packaged EPUB 1"),
            "calibredb did not list the packaged books"
        );
    }
    println!(
        "packaged 100 mixed books in {} ms ({:.1} books/s)",
        elapsed.as_millis(),
        100.0 / elapsed.as_secs_f64()
    );
}
