//! Contract tests for the scan plugin. Every action is a kernel command, the
//! library remains the single writer, and unloading the plugin leaves the
//! library plugin untouched.

use lorebook_kernel::{CommandError, CommandRegistry, CorePlugin, Kernel};
use lorebook_library_plugin::LibraryPlugin;
use lorebook_scan_plugin::ScanPlugin;
use serde_json::json;
use std::fs;
use std::sync::Arc;

fn kernel() -> Kernel {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(LibraryPlugin::default())).unwrap();
    kernel.load(Arc::new(ScanPlugin)).unwrap();
    kernel
}

fn open_empty_library(commands: &CommandRegistry) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Calibre Library");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .expect("create library");
    dir
}

fn scan_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path()
            .join("Ursula K. Le Guin - The Dispossessed (Hainish Cycle #1).epub"),
        b"one book",
    )
    .unwrap();
    dir
}

#[test]
fn the_scan_plugin_registers_its_commands_and_stays_inactive_without_library() {
    let inactive = Kernel::new();
    inactive.load(Arc::new(CorePlugin)).unwrap();
    inactive.load(Arc::new(ScanPlugin)).unwrap();
    assert!(!inactive.is_active("lorebook.scan"));

    let kernel = kernel();
    assert!(kernel.is_active("lorebook.scan"));
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    for name in [
        "scan.run",
        "scan.inbox",
        "scan.resolve",
        "scan.missing",
        "scan.locate",
        "scan.import",
        "scan.import_book",
        "scan.adopt",
    ] {
        assert!(commands.contains(name), "missing {name}");
    }
}

#[test]
fn a_missing_source_can_be_located_through_a_command() {
    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = open_empty_library(&commands);
    let books = scan_fixture();

    commands
        .invoke(
            "scan.run",
            json!({"path": books.path().to_string_lossy(), "recursive": true}),
        )
        .expect("scan");
    fs::remove_file(
        books
            .path()
            .join("Ursula K. Le Guin - The Dispossessed (Hainish Cycle #1).epub"),
    )
    .unwrap();
    let report = commands
        .invoke(
            "scan.run",
            json!({"path": books.path().to_string_lossy(), "recursive": true}),
        )
        .expect("rescan");
    assert_eq!(report["missing"], json!(1));

    let shelf = books.path().join("shelf");
    fs::create_dir_all(&shelf).unwrap();
    let moved = shelf.join("Ursula K. Le Guin - The Dispossessed (Hainish Cycle #1).epub");
    fs::write(&moved, b"one book").unwrap();

    let located = commands
        .invoke(
            "scan.locate",
            json!({"source": 1, "path": moved.to_string_lossy()}),
        )
        .expect("locate");
    assert_eq!(located["state"], json!("ok"));
    assert_eq!(located["path"], json!(moved.to_string_lossy()));

    let missing = commands.invoke("scan.missing", json!({})).expect("missing");
    assert_eq!(missing.as_array().unwrap().len(), 0);

    drop(library);
    drop(books);
}

#[test]
fn scan_run_parses_the_filename_and_returns_a_report() {
    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = open_empty_library(&commands);
    let books = scan_fixture();

    let report = commands
        .invoke(
            "scan.run",
            json!({"path": books.path().to_string_lossy(), "recursive": true}),
        )
        .expect("scan");

    assert_eq!(report["added"], json!(1));
    assert_eq!(report["inboxProposed"], json!(0));

    let page = commands
        .invoke("library.list", json!({"limit": 10, "offset": 0}))
        .expect("list");
    assert_eq!(page["total"], json!(1));
    assert_eq!(page["books"][0]["title"], json!("The Dispossessed"));
    assert_eq!(page["books"][0]["authors"], json!(["Ursula K. Le Guin"]));
    assert_eq!(page["books"][0]["series"], json!("Hainish Cycle"));

    drop(library);
    drop(books);
}

#[test]
fn a_duplicate_pair_is_listed_and_resolved_through_commands() {
    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = open_empty_library(&commands);

    let books = tempfile::tempdir().unwrap();
    fs::write(
        books.path().join("Author - Same Title.epub"),
        b"first version",
    )
    .unwrap();
    fs::write(
        books.path().join("Author - Same Title.pdf"),
        b"second version",
    )
    .unwrap();

    let report = commands
        .invoke("scan.run", json!({"path": books.path().to_string_lossy()}))
        .expect("scan");
    assert_eq!(report["added"], json!(2));
    assert_eq!(report["inboxProposed"], json!(1));

    let inbox = commands.invoke("scan.inbox", json!({})).expect("inbox");
    assert_eq!(inbox["pairs"].as_array().unwrap().len(), 1);
    assert_eq!(inbox["pairs"][0]["bookTitle"], json!("Same Title"));
    assert_eq!(inbox["pairs"][0]["otherBookTitle"], json!("Same Title"));
    let item = inbox["pairs"][0]["inboxItem"].as_i64().unwrap();

    let resolved = commands
        .invoke(
            "scan.resolve",
            json!({"item": item, "action": "keep_separate"}),
        )
        .expect("resolve");
    assert_eq!(resolved["outcome"], json!("keptSeparate"));

    let inbox = commands
        .invoke("scan.inbox", json!({}))
        .expect("inbox again");
    assert_eq!(inbox["pairs"].as_array().unwrap().len(), 0);

    drop(library);
    drop(books);
}

#[test]
fn scan_missing_lists_a_file_that_vanished() {
    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = open_empty_library(&commands);
    let books = tempfile::tempdir().unwrap();
    let path = books.path().join("Author - Gone.epub");
    fs::write(&path, b"will disappear").unwrap();

    commands
        .invoke("scan.run", json!({"path": books.path().to_string_lossy()}))
        .expect("scan");
    fs::remove_file(&path).unwrap();
    let report = commands
        .invoke("scan.run", json!({"path": books.path().to_string_lossy()}))
        .expect("rescan");
    assert_eq!(report["missing"], json!(1));

    let missing = commands.invoke("scan.missing", json!({})).expect("missing");
    assert_eq!(missing.as_array().unwrap().len(), 1);
    assert_eq!(missing[0]["bookTitle"], json!("Gone"));

    drop(library);
    drop(books);
}

#[test]
fn unloading_scan_removes_its_commands_but_not_the_library_plugin() {
    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    kernel.unload("lorebook.scan").unwrap();

    assert!(!kernel.is_active("lorebook.scan"));
    assert!(matches!(
        commands.invoke("scan.inbox", json!({})),
        Err(CommandError::NotFound(_))
    ));
    assert!(kernel.is_active("lorebook.library"));
    assert!(commands.contains("library.list"));
}

#[test]
fn scan_import_defaults_to_a_managed_copy_in_the_library() {
    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = open_empty_library(&commands);
    let books = scan_fixture();

    commands
        .invoke("scan.run", json!({"path": books.path().to_string_lossy()}))
        .expect("scan");

    let outcome = commands
        .invoke("scan.import", json!({"source": 1}))
        .expect("import");
    assert_eq!(outcome["kind"], json!("managed"));
    let imported = std::path::PathBuf::from(outcome["path"].as_str().unwrap());
    assert!(imported.exists(), "managed copy exists");
    assert_eq!(std::fs::read(&imported).unwrap(), b"one book");

    let page = commands
        .invoke("library.list", json!({"limit": 10, "offset": 0}))
        .expect("list");
    let book = page["books"][0]["id"].as_i64().unwrap();
    let detail = commands
        .invoke("library.get", json!({"id": book}))
        .expect("detail");
    assert_eq!(detail["formats"], json!(["epub"]));

    drop(library);
    drop(books);
}

#[test]
fn a_read_only_library_refuses_scan_writes_but_still_lists_the_inbox() {
    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = open_empty_library(&commands);
    let books = scan_fixture();
    let path = commands.invoke("library.path", json!({})).unwrap();

    commands.invoke("library.close", json!({})).unwrap();
    commands
        .invoke("library.open", json!({"path": path, "read_only": true}))
        .expect("open read-only");

    let err = commands
        .invoke("scan.run", json!({"path": books.path().to_string_lossy()}))
        .expect_err("a read-only library must refuse a scan");
    let message = format!("{err:?}");
    assert!(message.contains("read-only"), "unexpected error: {message}");

    // Reading is still allowed: the guard is on writes, not on the plugin.
    let inbox = commands.invoke("scan.inbox", json!({})).expect("inbox");
    assert_eq!(inbox["pairs"], json!([]));

    drop(library);
    drop(books);
}

#[test]
fn importing_with_index_text_makes_the_book_searchable_immediately() {
    let kernel = kernel();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = open_empty_library(&commands);
    let books = tempfile::tempdir().unwrap();
    fs::write(
        books.path().join("Anon - Field Notes.txt"),
        b"alpha beta gamma delta",
    )
    .unwrap();

    commands
        .invoke("scan.run", json!({"path": books.path().to_string_lossy()}))
        .unwrap();
    let outcome = commands
        .invoke("scan.import", json!({"source": 1, "index_text": true}))
        .unwrap();
    assert!(outcome["indexedChars"].as_i64().unwrap() > 0, "{outcome}");

    let hits = commands
        .invoke(
            "fts.text_search",
            json!({"query": "beta", "limit": 10, "offset": 0}),
        )
        .unwrap();
    assert_eq!(hits["total"], json!(1), "{hits}");

    drop(library);
    drop(books);
}
