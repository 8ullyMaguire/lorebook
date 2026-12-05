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
    kernel.load(Arc::new(LibraryPlugin::default())).unwrap();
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
        "library.switch",
        "library.open_list",
        "library.close",
        "library.path",
        "library.read_only",
        "library.list",
        "book.search",
        "search.saved",
        "search.save",
        "search.delete",
        "browse.facets",
        "library.virtuals",
        "fts.status",
        "history.undo",
        "history.redo",
        "history.status",
        "chain.run",
        "chain.save",
        "chain.list",
        "chain.delete",
        "chain.run_saved",
        "fts.reindex",
        "fts.search",
        "library.get",
        "book.update",
        "book.set_cover",
        "book.bulk_update",
        "library.recent",
        "metadata.providers",
        "metadata.search",
        "metadata.apply",
        "column.list",
        "column.create",
        "column.delete",
        "column.arrange",
        "reading.get",
        "reading.set",
        "profile.load",
        "profile.export",
        "column.rename",
        "column.set_template",
        "column.values",
        "column.set",
        "book.merge_preview",
        "book.merge",
        "book.trash",
        "book.restore",
        "library.trash",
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
    let expected = std::fs::canonicalize(&path).unwrap();
    assert_eq!(current, json!(expected.to_string_lossy()));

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
    kernel.load(Arc::new(LibraryPlugin::default())).unwrap();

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

#[test]
fn a_bulk_edit_applies_to_every_selected_book_and_nothing_else() {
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

    let ids = library
        .with_library(|library| {
            let conn = library.conn();
            let mut ids = Vec::new();
            for title in ["One", "Two", "Three"] {
                let id = lorebook_calibre::insert_book(conn, title, None, None, None)?;
                lorebook_calibre::update_book_metadata(
                    conn,
                    id,
                    &lorebook_calibre::BookEdit {
                        tags: Some(vec!["Old".into()]),
                        publisher: Some("Original".into()),
                        languages: Some(vec!["en".into()]),
                        ..Default::default()
                    },
                )?;
                ids.push(id);
            }
            Ok(ids)
        })
        .unwrap();

    let report = commands
        .invoke(
            "book.bulk_update",
            json!({
                "books": [ids[0], ids[1]],
                "edit": {
                    "addTags": ["New", "Shared"],
                    "removeTags": ["Old"],
                    "setPublisher": "Bulk Press",
                    "setSeries": "Saga",
                    "seriesIndex": 2.0,
                    "addLanguages": ["fr"],
                    "removeLanguages": ["en"]
                }
            }),
        )
        .expect("bulk edit");
    assert_eq!(report["updated"], json!(2));

    for id in [ids[0], ids[1]] {
        let book = library.get(id).unwrap().unwrap();
        assert!(
            book.tags.contains(&"New".to_string()),
            "tags: {:?}",
            book.tags
        );
        assert!(
            book.tags.contains(&"Shared".to_string()),
            "tags: {:?}",
            book.tags
        );
        assert!(
            !book.tags.contains(&"Old".to_string()),
            "tags: {:?}",
            book.tags
        );
        assert_eq!(book.publisher.as_deref(), Some("Bulk Press"));
        assert_eq!(book.series.as_deref(), Some("Saga"));
        assert_eq!(book.series_index, 2.0);
        assert_eq!(book.languages, vec!["fr".to_string()]);
    }

    let untouched = library.get(ids[2]).unwrap().unwrap();
    assert_eq!(untouched.tags, vec!["Old".to_string()]);
    assert_eq!(untouched.publisher.as_deref(), Some("Original"));
}

#[test]
fn a_bulk_edit_with_an_unknown_book_changes_nothing() {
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
            lorebook_calibre::insert_book(library.conn(), "Only", None, None, None)
        })
        .unwrap();

    let refused = commands.invoke(
        "book.bulk_update",
        json!({
            "books": [id, 999_999],
            "edit": {"addTags": ["Nope"]}
        }),
    );
    assert!(
        matches!(refused, Err(CommandError::Handler(_))),
        "refused: {refused:?}"
    );

    let book = library.get(id).unwrap().unwrap();
    assert!(book.tags.is_empty(), "tags: {:?}", book.tags);
}

#[test]
fn a_trashed_book_keeps_its_files_and_restores_with_its_metadata() {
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
            let id = lorebook_calibre::insert_book(conn, "Trashed", None, None, None)?;
            lorebook_calibre::update_book_metadata(
                conn,
                id,
                &lorebook_calibre::BookEdit {
                    authors: Some(vec!["Author".into()]),
                    tags: Some(vec!["keep".into()]),
                    publisher: Some("Press".into()),
                    languages: Some(vec!["en".into()]),
                    ..Default::default()
                },
            )?;
            Ok(id)
        })
        .unwrap();
    let book_dir = path.join("Author/Trashed (1)");
    std::fs::create_dir_all(&book_dir).unwrap();
    std::fs::write(book_dir.join("Trashed - Author.epub"), b"book bytes").unwrap();
    library
        .with_library(|library| {
            library.conn().execute(
                "UPDATE books SET path = 'Author/Trashed (1)' WHERE id = ?1",
                [id],
            )?;
            Ok(())
        })
        .unwrap();

    let trashed = commands
        .invoke("book.trash", json!({"books": [id]}))
        .expect("trash");
    assert_eq!(trashed["trashed"], json!(1));
    assert!(library.get(id).unwrap().is_none());
    assert!(!book_dir.exists(), "the book directory should have moved");

    let listed = commands.invoke("library.trash", json!({})).unwrap();
    let entries = listed["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["title"], json!("Trashed"));
    assert_eq!(entries[0]["authors"], json!(["Author"]));
    let trash_id = entries[0]["trashId"].as_i64().unwrap();

    let restored = commands
        .invoke("book.restore", json!({"trash": [trash_id]}))
        .expect("restore");
    let new_id = restored["books"][0].as_i64().unwrap();
    assert_ne!(new_id, id);
    let book = library.get(new_id).unwrap().unwrap();
    assert_eq!(book.title, "Trashed");
    assert_eq!(book.authors, vec!["Author".to_string()]);
    assert_eq!(book.tags, vec!["keep".to_string()]);
    assert_eq!(book.publisher.as_deref(), Some("Press"));
    assert_eq!(book.languages, vec!["en".to_string()]);

    let new_dir = path.join("Author").join(format!("Trashed ({new_id})"));
    assert_eq!(
        std::fs::read(new_dir.join("Trashed - Author.epub")).unwrap(),
        b"book bytes".to_vec()
    );
    let listed_after = commands.invoke("library.trash", json!({})).unwrap();
    assert!(listed_after["entries"].as_array().unwrap().is_empty());
}

#[test]
fn a_merge_preview_shows_conflicts_and_the_merge_keeps_both_files() {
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

    let (keeper, loser) = library
        .with_library(|library| {
            let conn = library.conn();
            let keeper = lorebook_calibre::insert_book(conn, "Keep", None, None, None)?;
            lorebook_calibre::update_book_metadata(
                conn,
                keeper,
                &lorebook_calibre::BookEdit {
                    authors: Some(vec!["Author".into()]),
                    tags: Some(vec!["one".into()]),
                    ..Default::default()
                },
            )?;
            let loser = lorebook_calibre::insert_book(conn, "Lose", None, None, None)?;
            lorebook_calibre::update_book_metadata(
                conn,
                loser,
                &lorebook_calibre::BookEdit {
                    authors: Some(vec!["Author".into()]),
                    tags: Some(vec!["two".into()]),
                    publisher: Some("Press".into()),
                    series: Some("Saga".into()),
                    series_index: Some(2.0),
                    comments: Some("description".into()),
                    ..Default::default()
                },
            )?;
            Ok((keeper, loser))
        })
        .unwrap();

    let keeper_dir = path.join(format!("Author/Keep ({keeper})"));
    let loser_dir = path.join(format!("Author/Lose ({loser})"));
    std::fs::create_dir_all(&keeper_dir).unwrap();
    std::fs::create_dir_all(&loser_dir).unwrap();
    std::fs::write(keeper_dir.join("Keep - Author.epub"), b"epub").unwrap();
    std::fs::write(loser_dir.join("Lose - Author.pdf"), b"pdf").unwrap();
    std::fs::write(loser_dir.join("cover.jpg"), b"\xFF\xD8\xFFjpeg").unwrap();
    library
        .with_library(|library| {
            let conn = library.conn();
            conn.execute(
                "UPDATE books SET path = ?2 WHERE id = ?1",
                rusqlite::params![keeper, format!("Author/Keep ({keeper})")],
            )?;
            conn.execute(
                "UPDATE books SET path = ?2, has_cover = 1 WHERE id = ?1",
                rusqlite::params![loser, format!("Author/Lose ({loser})")],
            )?;
            conn.execute(
                "INSERT INTO data (book, format, uncompressed_size, name)
                 VALUES (?1, 'EPUB', 4, ?2)",
                rusqlite::params![keeper, format!("Author/Keep ({keeper})/Keep - Author.epub")],
            )?;
            conn.execute(
                "INSERT INTO data (book, format, uncompressed_size, name)
                 VALUES (?1, 'PDF', 3, ?2)",
                rusqlite::params![loser, format!("Author/Lose ({loser})/Lose - Author.pdf")],
            )?;
            Ok(())
        })
        .unwrap();

    let preview = commands
        .invoke(
            "book.merge_preview",
            json!({"keeper": keeper, "loser": loser}),
        )
        .expect("preview");
    assert_eq!(preview["canMerge"], json!(true));
    let fields: Vec<String> = preview["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["field"].as_str().unwrap().to_string())
        .collect();
    assert!(fields.contains(&"title".to_string()), "fields: {fields:?}");
    assert!(fields.contains(&"tags".to_string()), "fields: {fields:?}");

    let merged = commands
        .invoke("book.merge", json!({"keeper": keeper, "loser": loser}))
        .expect("merge");
    assert!(merged["warnings"].as_array().unwrap().is_empty());
    assert!(library.get(loser).unwrap().is_none());
    let book = library.get(keeper).unwrap().unwrap();
    assert!(book.tags.contains(&"one".to_string()));
    assert!(book.tags.contains(&"two".to_string()));
    assert_eq!(book.publisher.as_deref(), Some("Press"));
    assert_eq!(book.series.as_deref(), Some("Saga"));
    assert_eq!(book.series_index, 2.0);
    assert_eq!(book.comments.as_deref(), Some("description"));
    assert!(book.has_cover);
    assert!(keeper_dir.join("Lose - Author.pdf").exists());
    assert!(keeper_dir.join("cover.jpg").exists());

    let formats: Vec<String> = library
        .with_library(|library| {
            let conn = library.conn();
            let mut stmt =
                conn.prepare("SELECT format FROM data WHERE book = ?1 ORDER BY format")?;
            let rows = stmt.query_map([keeper], |r| r.get(0))?;
            Ok(rows.collect::<std::result::Result<Vec<String>, _>>()?)
        })
        .unwrap();
    assert_eq!(formats, vec!["EPUB".to_string(), "PDF".to_string()]);
}

#[test]
fn a_merge_with_overlapping_formats_is_refused_before_any_change() {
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
    let (a, b) = library
        .with_library(|library| {
            let conn = library.conn();
            let a = lorebook_calibre::insert_book(conn, "A", None, None, None)?;
            let b = lorebook_calibre::insert_book(conn, "B", None, None, None)?;
            for (id, name) in [(a, "A.epub"), (b, "B.epub")] {
                conn.execute(
                    "INSERT INTO data (book, format, uncompressed_size, name) VALUES (?1, 'EPUB', 1, ?2)",
                    rusqlite::params![id, name],
                )?;
            }
            Ok((a, b))
        })
        .unwrap();

    let preview = commands
        .invoke("book.merge_preview", json!({"keeper": a, "loser": b}))
        .expect("preview");
    assert_eq!(preview["canMerge"], json!(false));
    assert!(preview["reason"]
        .as_str()
        .unwrap()
        .contains("both books hold EPUB"));

    let refused = commands.invoke("book.merge", json!({"keeper": a, "loser": b}));
    assert!(
        matches!(refused, Err(CommandError::Handler(_))),
        "refused: {refused:?}"
    );
    assert!(library.get(b).unwrap().is_some(), "loser must survive");
}

#[test]
fn custom_columns_cover_every_non_composite_datatype() {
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
            lorebook_calibre::insert_book(library.conn(), "Columns", None, None, None)
        })
        .unwrap();

    let columns = [
        ("mood", "Mood", "text", false, json!([])),
        ("moods", "Moods", "text", true, json!([])),
        ("arc", "Arc", "series", false, json!([])),
        ("score", "Score", "rating", false, json!([])),
        ("pages", "Pages", "int", false, json!([])),
        ("fav", "Favourite", "bool", false, json!([])),
        ("weight", "Weight", "float", false, json!([])),
        ("read_at", "Read at", "datetime", false, json!([])),
        ("note", "Note", "comments", false, json!([])),
        (
            "status",
            "Status",
            "enumeration",
            false,
            json!(["draft", "final"]),
        ),
    ];
    for (label, name, datatype, multiple, enum_values) in columns {
        commands
            .invoke(
                "column.create",
                json!({
                    "label": label,
                    "name": name,
                    "datatype": datatype,
                    "multiple": multiple,
                    "enumValues": enum_values
                }),
            )
            .unwrap_or_else(|e| panic!("create {label}: {e:?}"));
    }

    let listed = commands.invoke("column.list", json!({})).unwrap();
    let labels: Vec<String> = listed["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["label"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(labels.len(), 10, "labels: {labels:?}");
    assert!(labels.contains(&"moods".to_string()));

    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "mood", "value": "calm"}),
        )
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "moods", "value": ["quiet", "hopeful"]}),
        )
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "arc", "value": {"name": "Saga", "index": 2.0}}),
        )
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "score", "value": 8}),
        )
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "pages", "value": 320}),
        )
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "fav", "value": true}),
        )
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "weight", "value": 1.5}),
        )
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "read_at", "value": "2026-01-02"}),
        )
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "note", "value": "hello"}),
        )
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": id, "label": "status", "value": "final"}),
        )
        .unwrap();

    let values = commands
        .invoke("column.values", json!({"book": id}))
        .unwrap();
    let values = &values["values"];
    assert_eq!(values["mood"], json!("calm"));
    assert_eq!(values["moods"], json!(["quiet", "hopeful"]));
    assert_eq!(values["arc"]["name"], json!("Saga"));
    assert_eq!(values["arc"]["index"], json!(2.0));
    assert_eq!(values["score"], json!(8));
    assert_eq!(values["pages"], json!(320));
    assert_eq!(values["fav"], json!(true));
    assert_eq!(values["weight"], json!(1.5));
    assert_eq!(values["read_at"], json!("2026-01-02"));
    assert_eq!(values["note"], json!("hello"));
    assert_eq!(values["status"], json!("final"));

    let second = library
        .with_library(|library| {
            lorebook_calibre::insert_book(library.conn(), "Second", None, None, None)
        })
        .unwrap();
    commands
        .invoke(
            "column.set",
            json!({"book": second, "label": "mood", "value": "tense"}),
        )
        .unwrap();
    let page = commands
        .invoke(
            "library.custom_values_page",
            json!({"books": [id, second, 999]}),
        )
        .unwrap();
    assert_eq!(page[id.to_string()]["mood"], json!("calm"));
    assert_eq!(page[second.to_string()]["mood"], json!("tense"));
    assert_eq!(page["999"].as_object().unwrap().len(), 0);
    assert!(commands
        .invoke(
            "library.custom_values_page",
            json!({"books": (0..501).collect::<Vec<_>>()}),
        )
        .is_err());

    let tables: i64 = library
        .with_library(|library| {
            library
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master
                     WHERE type = 'table' AND name GLOB 'custom_column_[0-9]*'",
                    [],
                    |r| r.get(0),
                )
                .map_err(Into::into)
        })
        .unwrap();
    let links: i64 = library
        .with_library(|library| {
            library
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master
                     WHERE type = 'table' AND name LIKE 'books_custom_column_%_link'",
                    [],
                    |r| r.get(0),
                )
                .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(tables, 10, "one table per column");
    assert_eq!(
        links, 4,
        "rating, text, multiple text and series get link tables"
    );

    commands
        .invoke("column.delete", json!({"label": "note"}))
        .unwrap();
    let listed = commands.invoke("column.list", json!({})).unwrap();
    assert_eq!(listed["columns"].as_array().unwrap().len(), 9);
    let marked: i64 = library
        .with_library(|library| {
            library
                .conn()
                .query_row(
                    "SELECT mark_for_delete FROM custom_columns WHERE label = 'note'",
                    [],
                    |r| r.get(0),
                )
                .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(marked, 1);

    let composite = commands.invoke(
        "column.create",
        json!({"label": "made_of", "name": "Composite", "datatype": "composite"}),
    );
    assert!(
        matches!(composite, Err(CommandError::Handler(_))),
        "composite: {composite:?}"
    );
    let bad_label = commands.invoke(
        "column.create",
        json!({"label": "Bad", "name": "Bad", "datatype": "text"}),
    );
    assert!(
        matches!(bad_label, Err(CommandError::Handler(_))),
        "bad label: {bad_label:?}"
    );
}

#[test]
fn metadata_providers_are_listed_as_data() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let listed = commands.invoke("metadata.providers", json!({})).unwrap();
    let providers = listed["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 6);
    let ids: Vec<&str> = providers
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "openlibrary",
            "googlebooks",
            "hardcover",
            "dnb",
            "k10plus",
            "loc"
        ]
    );
    let dnb = providers
        .iter()
        .find(|p| p["id"] == "dnb")
        .expect("dnb entry");
    assert_eq!(dnb["enabled"], json!(true));
    assert_eq!(dnb["format"], json!("xml"));
    assert!(dnb.get("reason").is_none_or(|reason| reason.is_null()));

    let refused = commands.invoke(
        "metadata.search",
        json!({"provider": "hardcover", "query": "dune"}),
    );
    assert!(
        matches!(refused, Err(CommandError::Handler(_))),
        "refused: {refused:?}"
    );
    assert!(refused
        .unwrap_err()
        .to_string()
        .contains("needs an API key"));
}

#[test]
fn book_search_is_a_kernel_command_with_typed_args() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Search");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let page = commands
        .invoke("book.search", json!({"query": "dune"}))
        .unwrap();
    assert_eq!(page["total"], 0);
    assert!(page["books"].as_array().unwrap().is_empty());

    assert!(commands
        .invoke("book.search", json!({"query": "nosuchfield:x"}))
        .is_err());
    assert!(commands.invoke("book.search", json!({})).is_err());
}

#[test]
fn saved_searches_are_kernel_commands() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Saved");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let saved = commands
        .invoke(
            "search.save",
            json!({"name": "Herbert", "query": "author:herbert"}),
        )
        .unwrap();
    assert_eq!(saved["query"], "author:herbert");
    let listed = commands.invoke("search.saved", json!({})).unwrap();
    assert_eq!(listed["searches"].as_array().unwrap().len(), 1);

    assert!(commands
        .invoke(
            "search.save",
            json!({"name": "bad", "query": "nosuchfield:x"})
        )
        .is_err());
    let deleted = commands
        .invoke("search.delete", json!({"name": "Herbert"}))
        .unwrap();
    assert_eq!(deleted["deleted"], true);
    assert_eq!(
        commands.invoke("search.saved", json!({})).unwrap()["searches"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn facets_and_virtual_libraries_are_kernel_commands() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Browser");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let authors = commands
        .invoke("browse.facets", json!({"facet": "authors"}))
        .unwrap();
    assert_eq!(authors["facet"], "authors");
    assert!(authors["items"].as_array().unwrap().is_empty());
    assert!(commands
        .invoke("browse.facets", json!({"facet": "nope"}))
        .is_err());

    assert!(
        commands.invoke("library.virtuals", json!({})).unwrap()["libraries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    commands
        .invoke(
            "search.save",
            json!({"name": "Empty", "query": "title:nothing"}),
        )
        .unwrap();
    let virtuals = commands.invoke("library.virtuals", json!({})).unwrap();
    assert_eq!(virtuals["libraries"][0]["name"], "Empty");
    assert_eq!(virtuals["libraries"][0]["count"], 0);
}

#[test]
fn full_text_search_is_a_kernel_command_with_status() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Fts");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let status = commands.invoke("fts.status", json!({})).unwrap();
    assert_eq!(status["books"], 0);
    assert_eq!(status["indexed"], 0);
    assert_eq!(status["stale"], false);
    assert_eq!(
        commands.invoke("fts.reindex", json!({})).unwrap()["indexed"],
        0
    );
    let page = commands
        .invoke("fts.search", json!({"query": "anything"}))
        .unwrap();
    assert_eq!(page["total"], 0);
    assert!(page["hits"].as_array().unwrap().is_empty());
    assert!(commands.invoke("fts.search", json!({"query": ""})).is_err());
}

#[test]
fn composite_columns_are_a_kernel_command_with_a_template() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Composite");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let created = commands
        .invoke(
            "column.create",
            json!({
                "label": "label",
                "name": "Label",
                "datatype": "composite",
                "template": "{title:uppercase()} [{series_index:0>2.0f}]"
            }),
        )
        .unwrap();
    assert!(created["id"].as_i64().unwrap() > 0);
    let columns = commands.invoke("column.list", json!({})).unwrap();
    let column = columns["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["label"] == "label")
        .unwrap();
    assert_eq!(column["datatype"], "composite");
    assert_eq!(
        column["template"],
        "{title:uppercase()} [{series_index:0>2.0f}]"
    );

    assert!(commands
        .invoke(
            "column.create",
            json!({"label": "bad", "name": "Bad", "datatype": "composite"})
        )
        .is_err());
    assert!(commands
        .invoke(
            "column.create",
            json!({"label": "bad2", "name": "Bad", "datatype": "composite", "template": "{title"})
        )
        .is_err());

    let library = kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .unwrap();
    let book = library
        .with_library(|library| {
            lorebook_calibre::insert_book(library.conn(), "Dune", None, None, None)
        })
        .unwrap();
    let before = commands
        .invoke("column.values", json!({"book": book}))
        .unwrap();
    assert_eq!(before["values"]["label"], json!("DUNE [01]"));

    let changed = commands
        .invoke(
            "column.set_template",
            json!({"label": "label", "template": "{title} by {authors:default(\"unknown\")}"}),
        )
        .unwrap();
    assert_eq!(changed["changed"], json!(true));
    let after = commands
        .invoke("column.values", json!({"book": book}))
        .unwrap();
    assert_eq!(after["values"]["label"], json!("Dune by unknown"));

    assert!(commands
        .invoke(
            "column.set_template",
            json!({"label": "label", "template": "{title"})
        )
        .is_err());
    commands
        .invoke(
            "column.create",
            json!({"label": "plain", "name": "Plain", "datatype": "text"}),
        )
        .unwrap();
    assert!(commands
        .invoke(
            "column.set_template",
            json!({"label": "plain", "template": "{title}"})
        )
        .is_err());
}

#[test]
fn columns_can_be_ordered_hidden_and_renamed_through_commands() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Layout");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    for label in ["a", "b"] {
        commands
            .invoke(
                "column.create",
                json!({"label": label, "name": label.to_uppercase(), "datatype": "text"}),
            )
            .unwrap();
    }

    commands
        .invoke(
            "column.arrange",
            json!({"columns": [
                {"label": "b", "position": 1, "hidden": true},
                {"label": "a", "position": 2, "hidden": false}
            ]}),
        )
        .unwrap();
    let listed = commands.invoke("column.list", json!({})).unwrap();
    assert_eq!(listed["columns"][0]["label"], "b");
    assert_eq!(listed["columns"][0]["hidden"], true);
    assert_eq!(listed["columns"][1]["label"], "a");

    assert!(commands
        .invoke(
            "column.arrange",
            json!({"columns": [{"label": "missing", "position": 1, "hidden": false}]})
        )
        .is_err());
    commands
        .invoke("column.rename", json!({"label": "b", "name": "Bee"}))
        .unwrap();
    let listed = commands.invoke("column.list", json!({})).unwrap();
    assert_eq!(listed["columns"][0]["name"], "Bee");
    assert!(commands
        .invoke("column.rename", json!({"label": "missing", "name": "X"}))
        .is_err());
}

#[test]
fn a_library_profile_is_a_kernel_command_and_exports_merged_toml() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Profiled");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    let profile_file = path.join(".lorebook/profile.toml");
    std::fs::create_dir_all(profile_file.parent().unwrap()).unwrap();
    std::fs::write(
        &profile_file,
        "[ui]\ntheme = \"sepia\"\n\n[keys]\n\"j\" = \"book.next\"\n",
    )
    .unwrap();

    let profile = commands.invoke("profile.load", json!({})).unwrap();
    assert_eq!(profile["ui"]["theme"], "sepia");
    assert_eq!(profile["keys"]["j"], "book.next");
    assert_eq!(profile["ui"]["density"], "comfortable");

    let exported = dir.path().join("exported.toml");
    commands
        .invoke(
            "profile.export",
            json!({"path": exported.to_string_lossy()}),
        )
        .unwrap();
    let reloaded = lorebook_profile::load(&exported, &dir.path().join("absent.toml")).unwrap();
    assert_eq!(reloaded.ui.theme, "sepia");
    assert_eq!(reloaded.keys.get("j").unwrap(), "book.next");

    commands
        .invoke(
            "profile.save_view",
            json!({
                "name": "Reading",
                "query": "tag:reading",
                "columns": ["title", "authors"],
                "sort": "-title",
                "groupBy": "authors"
            }),
        )
        .unwrap();
    let profile = commands.invoke("profile.load", json!({})).unwrap();
    assert_eq!(profile["views"][0]["name"], "Reading");
    assert_eq!(profile["views"][0]["groupBy"], "authors");
    assert_eq!(profile["keys"]["j"], "book.next");
}

#[test]
fn reading_positions_round_trip_through_commands() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Reading");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    // The library has no book; insert one through a fresh connection.
    let opened = lorebook_calibre::Library::open(&path).unwrap();
    opened
        .conn()
        .execute("INSERT INTO books (title) VALUES ('Dune')", [])
        .unwrap();
    drop(opened);

    let missing = commands
        .invoke(
            "reading.get",
            json!({"book": 1, "format": "EPUB", "device": "laptop"}),
        )
        .unwrap();
    assert!(missing.is_null());

    let written = commands
        .invoke(
            "reading.set",
            json!({"book": 1, "format": "EPUB", "device": "laptop", "cfi": "epubcfi(/6/2)", "posFrac": 0.25}),
        )
        .unwrap();
    assert_eq!(written["posFrac"], 0.25);
    let read_back = commands
        .invoke(
            "reading.get",
            json!({"book": 1, "format": "EPUB", "device": "laptop"}),
        )
        .unwrap();
    assert_eq!(read_back["cfi"], "epubcfi(/6/2)");
    let chapter = commands
        .invoke(
            "reading.set",
            json!({"book": 1, "format": "EPUB", "device": "laptop", "chapter": 2, "posFrac": 0.5}),
        )
        .unwrap();
    assert_eq!(chapter["cfi"], "epubcfi(/6/6!/4)");
    let read_chapter = commands
        .invoke(
            "reading.get",
            json!({"book": 1, "format": "EPUB", "device": "laptop"}),
        )
        .unwrap();
    assert_eq!(read_chapter["cfi"], "epubcfi(/6/6!/4)");
    let listed = commands
        .invoke(
            "reading.list",
            json!({"book_ids": [1, 999], "device": "laptop"}),
        )
        .unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed[0]["book"], 1);
    assert_eq!(listed[0]["posFrac"], 0.5);
    assert!(commands
        .invoke(
            "reading.set",
            json!({"book": 1, "format": "EPUB", "device": "laptop", "posFrac": 2.0}),
        )
        .is_err());
}

#[test]
fn undo_reverts_a_write_and_redo_replays_it() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Undo");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    let opened = lorebook_calibre::Library::open(&path).unwrap();
    opened
        .conn()
        .execute("INSERT INTO books (title) VALUES ('Before')", [])
        .unwrap();
    drop(opened);
    commands
        .invoke("library.open", json!({"path": path.to_string_lossy()}))
        .unwrap();
    // Re-opening resets history; make sure the edit is after it.
    commands
        .invoke("book.update", json!({"id": 1, "edit": {"title": "After"}}))
        .unwrap();
    let title = || -> String {
        let opened = lorebook_calibre::Library::open(&path).unwrap();
        opened
            .conn()
            .query_row("SELECT title FROM books WHERE id = 1", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(title(), "After");
    let status = commands.invoke("history.status", json!({})).unwrap();
    assert!(status["undo"].as_u64().unwrap() >= 1);

    assert_eq!(commands.invoke("history.undo", json!({})).unwrap(), true);
    assert_eq!(title(), "Before");
    assert_eq!(commands.invoke("history.undo", json!({})).unwrap(), false);

    assert_eq!(commands.invoke("history.redo", json!({})).unwrap(), true);
    assert_eq!(title(), "After");
    assert_eq!(commands.invoke("history.redo", json!({})).unwrap(), false);
}

#[test]
fn chain_steps_render_templates_from_context() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("ChainTemplates");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    let opened = lorebook_calibre::Library::open(&path).unwrap();
    opened
        .conn()
        .execute("INSERT INTO books (title) VALUES ('placeholder')", [])
        .unwrap();
    drop(opened);
    commands
        .invoke("library.open", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let run = commands
        .invoke(
            "chain.run",
            json!({
                "steps": [{
                    "command": "book.update",
                    "args": {"id": 1, "edit": {"title": "{title:uppercase()}"}}
                }],
                "context": {"title": "dune messiah"}
            }),
        )
        .unwrap();
    assert_eq!(run["steps"], 1);
    let book = commands.invoke("library.get", json!({"id": 1})).unwrap();
    assert_eq!(book["title"], json!("DUNE MESSIAH"));
}

#[test]
fn chains_run_and_saved_chains_are_macros() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let path = dir.path().join("Chains");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    let opened = lorebook_calibre::Library::open(&path).unwrap();
    opened
        .conn()
        .execute("INSERT INTO books (title) VALUES ('One')", [])
        .unwrap();
    opened
        .conn()
        .execute("INSERT INTO books (title) VALUES ('Two')", [])
        .unwrap();
    drop(opened);
    commands
        .invoke("library.open", json!({"path": path.to_string_lossy()}))
        .unwrap();

    let steps = json!([
        {"command": "book.update", "args": {"id": 1, "edit": {"title": "Uno"}}},
        {"command": "book.update", "args": {"id": 2, "edit": {"title": "Dos"}}}
    ]);
    let run = commands
        .invoke("chain.run", json!({"steps": steps}))
        .unwrap();
    assert_eq!(run["steps"], 2);

    commands
        .invoke("chain.save", json!({"name": "rename", "steps": steps}))
        .unwrap();
    let listed = commands.invoke("chain.list", json!({})).unwrap();
    assert_eq!(listed[0]["name"], "rename");
    commands
        .invoke("chain.run_saved", json!({"name": "rename"}))
        .unwrap();
    assert_eq!(
        commands
            .invoke("chain.delete", json!({"name": "rename"}))
            .unwrap(),
        true
    );
    assert!(commands
        .invoke("chain.run_saved", json!({"name": "rename"}))
        .is_err());

    // A failing step names its position and stops the chain.
    let error = commands
        .invoke(
            "chain.run",
            json!({"steps": [
                {"command": "book.update", "args": {"id": 1, "edit": {"title": "Okay"}}},
                {"command": "book.search", "args": {"query": "rating:nope"}}
            ]}),
        )
        .unwrap_err();
    assert!(error.to_string().contains("step 2"));
    // Nested chains are refused at parse time.
    assert!(commands
        .invoke(
            "chain.run",
            json!({"steps": [{"command": "chain.run", "args": {}}]}),
        )
        .is_err());
}

#[test]
fn metadata_backfill_fills_only_blank_fields_from_a_provider() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            let body = r#"{"docs":[{"title":"Dune","authors":["Frank Herbert"],"isbn":"9780441013593","language":"en","subjects":["Science fiction"],"key":"dune"}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let providers = format!(
        r#"[{{"id":"fixture","name":"Fixture","requiresKey":false,"capabilities":{{"covers":false,"subjects":true,"language":true,"freeText":true}},"enabled":true,"searchUrl":"http://127.0.0.1:{port}/search?q={{query}}","fields":{{"items":"docs","title":"title","authors":"authors","isbn":"isbn","language":"language","subjects":"subjects","id":"key"}}}}]"#
    );
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("Library");
    let conn = lorebook_calibre::create_library(&library_path).unwrap();
    conn.execute(
        "INSERT INTO books (title, sort) VALUES ('Dune', 'Dune')",
        [],
    )
    .unwrap();
    drop(conn);

    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel
        .load(Arc::new(LibraryPlugin::with_providers_json(providers)))
        .unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands
        .invoke(
            "library.open",
            json!({"path": library_path.to_string_lossy()}),
        )
        .unwrap();
    let report = commands
        .invoke(
            "metadata.backfill",
            json!({"provider": "fixture", "books": [1], "apply": true}),
        )
        .unwrap();
    assert_eq!(report["books"][0]["applied"], true);
    let fields = report["books"][0]["fields"].as_array().unwrap();
    for field in ["authors", "tags", "languages", "identifiers"] {
        assert!(fields.iter().any(|value| value == field), "{field} missing");
    }

    let book = commands.invoke("library.get", json!({"id": 1})).unwrap();
    assert_eq!(book["authors"][0], "Frank Herbert");
    assert_eq!(book["tags"][0], "Science fiction");

    let again = commands
        .invoke(
            "metadata.backfill",
            json!({"provider": "fixture", "books": [1], "apply": true}),
        )
        .unwrap();
    assert!(again["books"][0]["fields"].as_array().unwrap().is_empty());
    assert_eq!(again["books"][0]["applied"], false);
}

#[test]
fn metadata_apply_takes_only_the_selected_suggestion_fields() {
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("Library");
    let conn = lorebook_calibre::create_library(&library_path).unwrap();
    conn.execute(
        "INSERT INTO books (title, sort) VALUES ('Old Title', 'Old Title')",
        [],
    )
    .unwrap();
    drop(conn);

    let kernel = kernel_with_library();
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
            "book.update",
            json!({
                "id": 1,
                "edit": {
                    "title": "Old Title",
                    "authors": ["Old Author"],
                    "tags": ["keep"],
                    "languages": ["eng"],
                    "identifiers": [
                        {"scheme": "isbn", "value": "old-isbn"},
                        {"scheme": "ao3", "value": "123"}
                    ]
                }
            }),
        )
        .unwrap();

    let suggestion = json!({
        "provider": "fixture",
        "id": "dune",
        "title": "New Title",
        "authors": ["New Author"],
        "year": 1965,
        "isbn": "9780441013593",
        "language": "fre",
        "subjects": ["one", "two"],
        "coverUrl": null
    });
    let applied = commands
        .invoke(
            "metadata.apply",
            json!({
                "book": 1,
                "suggestion": suggestion,
                "fields": ["title", "tags", "isbn"]
            }),
        )
        .unwrap();

    assert_eq!(applied["title"], "New Title");
    assert_eq!(applied["authors"], json!(["Old Author"]));
    assert_eq!(applied["tags"], json!(["keep", "one", "two"]));
    assert_eq!(applied["languages"], json!(["eng"]));
    let identifiers = applied["identifiers"].as_array().unwrap();
    assert_eq!(identifiers.len(), 2, "{identifiers:?}");
    assert!(
        identifiers
            .iter()
            .any(|identifier| identifier["scheme"] == "isbn"
                && identifier["value"] == "9780441013593"),
        "{identifiers:?}"
    );
    assert!(
        identifiers
            .iter()
            .any(|identifier| identifier["scheme"] == "ao3" && identifier["value"] == "123"),
        "unrelated identifiers must survive: {identifiers:?}"
    );

    let second = commands
        .invoke(
            "metadata.apply",
            json!({
                "book": 1,
                "suggestion": suggestion,
                "fields": ["authors", "language"]
            }),
        )
        .unwrap();
    assert_eq!(second["authors"], json!(["New Author"]));
    assert_eq!(second["languages"], json!(["fre"]));
    assert_eq!(second["title"], "New Title");
    assert_eq!(second["tags"], json!(["keep", "one", "two"]));

    assert!(commands
        .invoke(
            "metadata.apply",
            json!({"book": 1, "suggestion": suggestion, "fields": []}),
        )
        .is_err());
    assert!(commands
        .invoke(
            "metadata.apply",
            json!({"book": 1, "suggestion": suggestion, "fields": ["publisher"]}),
        )
        .is_err());
}

#[test]
fn book_text_is_indexed_and_searched_through_commands() {
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("Library");
    let note = dir.path().join("note.txt");
    std::fs::write(&note, "The spice must flow. Fear is the mind killer.").unwrap();
    let conn = lorebook_calibre::create_library(&library_path).unwrap();
    conn.execute(
        "INSERT INTO books (title, sort) VALUES ('Dune', 'Dune')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO book_sources (book, format, kind, path, content_hash)
         VALUES (1, 'TXT', 'managed', ?1, 'text-hash')",
        [note.to_string_lossy()],
    )
    .unwrap();
    drop(conn);

    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands
        .invoke(
            "library.open",
            json!({"path": library_path.to_string_lossy()}),
        )
        .unwrap();
    let indexed = commands
        .invoke("fts.index_text", json!({"book": 1}))
        .unwrap();
    assert!(indexed["chars"].as_i64().unwrap() > 20);

    let page = commands
        .invoke("fts.text_search", json!({"query": "spice"}))
        .unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["hits"][0]["book"]["title"], "Dune");
    assert!(page["hits"][0]["snippet"]
        .as_str()
        .unwrap()
        .contains("[spice]"));

    let status = commands.invoke("fts.text_status", json!({})).unwrap();
    assert_eq!(status["indexed"], 1);
    assert_eq!(status["books"], 1);
}

#[test]
fn text_index_all_sweeps_every_readable_source() {
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("Library");
    let conn = lorebook_calibre::create_library(&library_path).unwrap();
    for (id, title, body) in [(1, "One", "alpha body"), (2, "Two", "beta body")] {
        conn.execute(
            "INSERT INTO books (id, title, sort) VALUES (?1, ?2, ?2)",
            rusqlite::params![id, title],
        )
        .unwrap();
        let path = dir.path().join(format!("{title}.txt"));
        std::fs::write(&path, body).unwrap();
        conn.execute(
            "INSERT INTO book_sources (book, format, kind, path, content_hash)
             VALUES (?1, 'TXT', 'managed', ?2, ?3)",
            rusqlite::params![id, path.to_string_lossy(), format!("hash-{id}")],
        )
        .unwrap();
    }
    drop(conn);

    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands
        .invoke(
            "library.open",
            json!({"path": library_path.to_string_lossy()}),
        )
        .unwrap();
    let events = kernel
        .require_service::<lorebook_kernel::EventBus>("events")
        .unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    events.on("fts.index.progress", move |event| {
        sink.lock().unwrap().push((
            event.payload["done"].clone(),
            event.payload["total"].clone(),
        ));
    });
    let report = commands.invoke("fts.index_all", json!({})).unwrap();
    assert_eq!(report["indexed"], 2);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.first(), Some(&(json!(0), json!(2))), "{seen:?}");
    assert_eq!(seen.last(), Some(&(json!(2), json!(2))), "{seen:?}");
    assert!(report["failed"].as_array().unwrap().is_empty());
    let page = commands
        .invoke("fts.text_search", json!({"query": "beta"}))
        .unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["hits"][0]["book"]["title"], "Two");
}

#[test]
fn two_libraries_stay_open_and_switch_without_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let library = kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .unwrap();
    let first = dir.path().join("First");
    let second = dir.path().join("Second");

    commands
        .invoke("library.create", json!({"path": first.to_string_lossy()}))
        .unwrap();
    library
        .with_library(|opened| {
            lorebook_calibre::insert_book(opened.conn(), "First Book", None, None, None)
        })
        .unwrap();
    assert_eq!(
        commands.invoke("library.list", json!({})).unwrap()["total"],
        json!(1)
    );

    commands
        .invoke("library.create", json!({"path": second.to_string_lossy()}))
        .unwrap();
    library
        .with_library(|opened| {
            lorebook_calibre::insert_book(opened.conn(), "Second Book", None, None, None)
        })
        .unwrap();
    assert_eq!(
        commands.invoke("library.list", json!({})).unwrap()["total"],
        json!(1)
    );

    let switched = commands
        .invoke("library.switch", json!({"path": first.to_string_lossy()}))
        .unwrap();
    assert_eq!(switched, json!(1));
    let listed = commands.invoke("library.list", json!({})).unwrap();
    assert_eq!(listed["books"][0]["title"], json!("First Book"));

    let open = commands.invoke("library.open_list", json!({})).unwrap();
    assert_eq!(open["paths"].as_array().unwrap().len(), 2);
    assert!(open["paths"][0].as_str().unwrap().ends_with("First"));

    commands.invoke("library.close", json!({})).unwrap();
    commands
        .invoke("library.switch", json!({"path": second.to_string_lossy()}))
        .unwrap();
    let listed = commands.invoke("library.list", json!({})).unwrap();
    assert_eq!(listed["books"][0]["title"], json!("Second Book"));
    assert!(commands
        .invoke(
            "library.switch",
            json!({"path": dir.path().join("Missing").to_string_lossy()})
        )
        .is_err());
}

#[test]
fn column_set_format_is_a_kernel_command() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Format Library");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    commands
        .invoke(
            "column.create",
            json!({"label": "when", "name": "When", "datatype": "datetime"}),
        )
        .unwrap();

    let changed = commands
        .invoke(
            "column.set_format",
            json!({"label": "when", "dateFormat": "yyyy/MM/dd"}),
        )
        .unwrap();
    assert_eq!(changed, json!({"changed": true}));

    let listed = commands.invoke("column.list", json!({})).unwrap();
    let when = listed["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|column| column["label"] == "when")
        .unwrap();
    assert_eq!(when["dateFormat"], json!("yyyy/MM/dd"));
    assert!(when["numberFormat"].is_null());

    let wrong = commands.invoke(
        "column.set_format",
        json!({"label": "when", "numberFormat": "{0:04d}"}),
    );
    assert!(matches!(wrong, Err(CommandError::Handler(_))));
    assert!(wrong.unwrap_err().to_string().contains("not int or float"));
}

#[test]
fn profile_reorder_views_is_a_kernel_command() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Views Library");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    for name in ["A", "B"] {
        commands
            .invoke(
                "profile.save_view",
                json!({"name": name, "query": format!("tag:{}", name.to_lowercase())}),
            )
            .unwrap();
    }
    commands
        .invoke("profile.reorder_views", json!({"names": ["B", "A"]}))
        .unwrap();
    let loaded = commands.invoke("profile.load", json!({})).unwrap();
    let names: Vec<&str> = loaded["views"]
        .as_array()
        .unwrap()
        .iter()
        .map(|view| view["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["B", "A"]);

    let unknown = commands.invoke("profile.reorder_views", json!({"names": ["B", "missing"]}));
    assert!(matches!(unknown, Err(CommandError::Handler(_))));
}

#[test]
fn built_in_column_templates_render_in_list_and_get() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Templates");
    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    let opened = lorebook_calibre::Library::open(&path).unwrap();
    opened
        .conn()
        .execute(
            "INSERT INTO books (title, sort) VALUES ('Dune Messiah', 'Dune Messiah')",
            [],
        )
        .unwrap();
    drop(opened);
    commands
        .invoke(
            "book.update",
            json!({
                "id": 1,
                "edit": {
                    "authors": ["Frank Herbert"],
                    "series": "Dune",
                    "seriesIndex": 1.0,
                    "tags": ["Classic"],
                    "identifiers": [{"scheme": "isbn", "value": "9780441172719"}]
                }
            }),
        )
        .unwrap();
    std::fs::create_dir_all(path.join(".lorebook")).unwrap();
    std::fs::write(
        path.join(".lorebook/profile.toml"),
        r#"
[ui]
[ui.columnTemplates]
title = "{title:uppercase()}"
authors = "{authors:replace(\" \", \"_\")}"
series = "{series} #{series_index}"
identifiers = "{identifiers:select(isbn)}"
"#,
    )
    .unwrap();

    let listed = commands
        .invoke("library.list", json!({"limit": 10, "offset": 0}))
        .unwrap();
    let book = &listed["books"][0];
    assert_eq!(book["display"]["title"], json!("DUNE MESSIAH"));
    assert_eq!(book["display"]["authors"], json!("Frank_Herbert"));
    assert_eq!(book["display"]["series"], json!("Dune #1"));

    let fetched = commands.invoke("library.get", json!({"id": 1})).unwrap();
    assert_eq!(fetched["display"]["title"], json!("DUNE MESSIAH"));
    assert_eq!(fetched["display"]["series"], json!("Dune #1"));
    assert_eq!(fetched["display"]["identifiers"], json!("9780441172719"));
}
