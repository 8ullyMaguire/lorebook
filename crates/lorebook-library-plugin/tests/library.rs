//! Contract tests for the library plugin. The plugin must provide the same
//! operations the old `AppState` grew one Tauri command at a time, but through
//! the kernel: services for callers, commands for every action.

use lorebook_kernel::{CommandError, CommandRegistry, CorePlugin, Kernel};
use lorebook_library_plugin::LibraryPlugin;
use serde_json::json;
use std::sync::Arc;

fn kernel_with_library() -> Kernel {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(LibraryPlugin)).unwrap();
    kernel
}

#[test]
fn the_library_plugin_registers_its_commands_and_service() {
    let kernel = kernel_with_library();

    assert!(kernel.is_active("lorebook.library"));
    assert!(kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .is_some());

    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    for name in [
        "library.create",
        "library.open",
        "library.close",
        "library.path",
        "library.read_only",
        "library.list",
        "library.get",
        "book.update",
        "book.set_cover",
    ] {
        assert!(commands.contains(name), "missing {name}");
    }
}

#[test]
fn create_list_get_and_close_work_through_commands() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Calibre Library");

    let created = commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    assert_eq!(created, json!(0));

    let listed = commands
        .invoke("library.list", json!({"limit": 10, "offset": 0}))
        .unwrap();
    assert_eq!(listed["total"], json!(0));
    assert_eq!(listed["books"], json!([]));

    let current = commands.invoke("library.path", json!({})).unwrap();
    assert_eq!(current, json!(path.to_string_lossy()));

    assert_eq!(
        commands.invoke("library.close", json!({})).unwrap(),
        json!(null)
    );
    assert!(matches!(
        commands.invoke("library.list", json!({})),
        Err(CommandError::Handler(_))
    ));
}

#[test]
fn loading_the_library_plugin_without_the_core_leaves_it_inactive() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(LibraryPlugin)).unwrap();

    assert!(!kernel.is_active("lorebook.library"));
    assert!(kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .is_none());
}

#[test]
fn unloading_the_library_plugin_removes_its_commands() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();

    kernel.unload("lorebook.library").unwrap();

    assert!(!kernel.is_active("lorebook.library"));
    assert!(matches!(
        commands.invoke("library.path", json!({})),
        Err(CommandError::NotFound(_))
    ));
    assert!(kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .is_none());
}

#[test]
fn a_library_can_be_reopened_read_only_and_says_so() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Calibre Library");

    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    commands.invoke("library.close", json!({})).unwrap();

    let count = commands
        .invoke(
            "library.open",
            json!({"path": path.to_string_lossy(), "read_only": true}),
        )
        .expect("open read-only");
    assert_eq!(count, json!(0));
    assert_eq!(
        commands.invoke("library.read_only", json!({})).unwrap(),
        json!(true)
    );

    // Reads still work through the Calibre `meta` view.
    let listed = commands
        .invoke("library.list", json!({"limit": 10, "offset": 0}))
        .expect("list read-only");
    assert_eq!(listed["total"], json!(0));

    commands.invoke("library.close", json!({})).unwrap();
    commands
        .invoke("library.open", json!({"path": path.to_string_lossy()}))
        .unwrap();
    assert_eq!(
        commands.invoke("library.read_only", json!({})).unwrap(),
        json!(false)
    );
}

#[test]
fn a_book_edit_round_trips_through_commands_and_refuses_a_stale_write() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Calibre Library");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let id = library
        .with_library(|library| {
            lorebook_calibre::insert_book(library.conn(), "Old Title", None, None, None)
        })
        .unwrap();
    let before = commands.invoke("library.get", json!({"id": id})).unwrap();
    let modified = before["lastModified"].as_str().expect("lastModified");

    let edited = commands
        .invoke(
            "book.update",
            json!({
                "id": id,
                "edit": {
                    "title": "New Title",
                    "authors": ["Author One", "Author Two"],
                    "series": "The Series",
                    "seriesIndex": 2.5,
                    "tags": ["fantasy", "adventure"],
                    "publisher": "A Press",
                    "languages": ["en", "fr"],
                    "identifiers": [{"scheme": "isbn", "value": "9781234567890"}],
                    "comments": "A description.",
                    "expectedModified": modified
                }
            }),
        )
        .expect("update book");

    assert_eq!(edited["title"], json!("New Title"));
    assert_eq!(edited["authors"], json!(["Author One", "Author Two"]));
    assert_eq!(edited["series"], json!("The Series"));
    assert_eq!(edited["seriesIndex"], json!(2.5));
    assert_eq!(edited["tags"], json!(["adventure", "fantasy"]));
    assert_eq!(edited["publisher"], json!("A Press"));
    assert_eq!(edited["languages"], json!(["en", "fr"]));
    assert_eq!(edited["comments"], json!("A description."));
    assert_eq!(edited["identifiers"][0]["scheme"], json!("isbn"));
    assert_eq!(edited["identifiers"][0]["value"], json!("9781234567890"));

    // The same shape comes back from a fresh read.
    let reread = commands.invoke("library.get", json!({"id": id})).unwrap();
    assert_eq!(reread["title"], json!("New Title"));
    assert_eq!(reread["publisher"], json!("A Press"));

    // A stale edit is refused before anything is written.
    let stale = commands.invoke(
        "book.update",
        json!({"id": id, "edit": {"title": "Stale", "expectedModified": modified}}),
    );
    assert!(matches!(stale, Err(CommandError::Handler(_))));
    let untouched = commands.invoke("library.get", json!({"id": id})).unwrap();
    assert_eq!(untouched["title"], json!("New Title"));
}

#[test]
fn an_edit_can_clear_optional_fields() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Calibre Library");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let id = library
        .with_library(|library| {
            lorebook_calibre::insert_book(library.conn(), "Title", None, None, None)
        })
        .unwrap();
    commands
        .invoke(
            "book.update",
            json!({"id": id, "edit": {
                "series": "S", "tags": ["t"], "publisher": "P",
                "languages": ["en"], "comments": "c"
            }}),
        )
        .unwrap();

    let cleared = commands
        .invoke(
            "book.update",
            json!({"id": id, "edit": {
                "series": "", "tags": [], "publisher": "",
                "languages": [], "identifiers": [], "comments": ""
            }}),
        )
        .expect("clear fields");

    assert_eq!(cleared["series"], json!(null));
    assert_eq!(cleared["tags"], json!([]));
    assert_eq!(cleared["publisher"], json!(null));
    assert_eq!(cleared["languages"], json!([]));
    assert_eq!(cleared["comments"], json!(null));
}

#[test]
fn an_empty_title_is_refused() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Calibre Library");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    let id = library
        .with_library(|library| {
            lorebook_calibre::insert_book(library.conn(), "Title", None, None, None)
        })
        .unwrap();

    let result = commands.invoke("book.update", json!({"id": id, "edit": {"title": "   "}}));
    assert!(matches!(result, Err(CommandError::Handler(_))));
}

#[test]
fn a_cover_can_be_set_from_an_image_file() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Calibre Library");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let id = library
        .with_library(|library| {
            let conn = library.conn();
            let id = lorebook_calibre::insert_book(conn, "Covered", None, None, None)?;
            conn.execute(
                "UPDATE books SET path = 'Author/Covered (1)' WHERE id = ?1",
                [id],
            )?;
            Ok(id)
        })
        .unwrap();
    let book_dir = path.join("Author/Covered (1)");
    std::fs::create_dir_all(&book_dir).unwrap();

    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let image = dir.path().join("new-cover.png");
    std::fs::write(&image, png).unwrap();

    let updated = commands
        .invoke(
            "book.set_cover",
            json!({"book": id, "path": image.to_string_lossy()}),
        )
        .expect("set cover");
    assert_eq!(updated["hasCover"], json!(true));
    assert_eq!(
        std::fs::read(book_dir.join("cover.png")).unwrap(),
        png.to_vec()
    );
    let flagged: i64 = library
        .with_library(|library| {
            library
                .conn()
                .query_row("SELECT has_cover FROM books WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(flagged, 1);
}
