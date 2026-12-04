//! Search integration tests against a real Calibre library created by this
//! crate's own `create_library`, so the triggers and views are the real ones.

use lorebook_calibre::{
    create_custom_column, create_library, ensure_author, ensure_publisher, ensure_series,
    ensure_tag, insert_book, link_author, link_publisher, link_tag, search_books, set_comment,
    set_custom_value,
};
use rusqlite::Connection;

fn setup() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = create_library(dir.path()).unwrap();

    let dune = insert_book(&conn, "Dune", None, None, None).unwrap();
    let messiah = insert_book(&conn, "Dune Messiah", None, None, None).unwrap();
    let neuro = insert_book(&conn, "Neuromancer", None, None, None).unwrap();

    let herbert = ensure_author(&conn, "Frank Herbert").unwrap();
    let gibson = ensure_author(&conn, "William Gibson").unwrap();
    link_author(&conn, dune, herbert).unwrap();
    link_author(&conn, messiah, herbert).unwrap();
    link_author(&conn, neuro, gibson).unwrap();

    let dune_series = ensure_series(&conn, "Dune").unwrap();
    for book in [dune, messiah] {
        conn.execute(
            "INSERT INTO books_series_link (book, series) VALUES (?1, ?2)",
            [book, dune_series],
        )
        .unwrap();
    }

    let scifi = ensure_tag(&conn, "sci-fi").unwrap();
    let cyber = ensure_tag(&conn, "cyberpunk").unwrap();
    link_tag(&conn, dune, scifi).unwrap();
    link_tag(&conn, messiah, scifi).unwrap();
    link_tag(&conn, neuro, cyber).unwrap();

    let ace = ensure_publisher(&conn, "Ace").unwrap();
    for book in [dune, messiah, neuro] {
        link_publisher(&conn, book, ace).unwrap();
    }

    set_comment(&conn, dune, "A desert planet and a prophecy").unwrap();
    set_comment(&conn, neuro, "Cyberspace and artificial intelligence").unwrap();

    for (book, rating) in [(dune, 9), (messiah, 8), (neuro, 10)] {
        conn.execute(
            "INSERT OR IGNORE INTO ratings (id, rating) VALUES (?1, ?1)",
            [rating],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO books_ratings_link (book, rating) VALUES (?1, ?2)",
            [book, rating],
        )
        .unwrap();
    }
    for (book, format) in [(dune, "EPUB"), (messiah, "EPUB"), (neuro, "PDF")] {
        conn.execute(
            "INSERT INTO data (book, format, uncompressed_size, name) VALUES (?1, ?2, 1, 'x')",
            rusqlite::params![book, format],
        )
        .unwrap();
    }

    let mood = create_custom_column(&conn, "mood", "Mood", "text", false, &[]).unwrap();
    assert!(mood > 0);
    set_custom_value(&conn, dune, "mood", &serde_json::json!("dark")).unwrap();
    set_custom_value(&conn, messiah, "mood", &serde_json::json!("hopeful")).unwrap();

    (dir, conn)
}

fn titles(conn: &Connection, query: &str) -> Vec<String> {
    let page = search_books(conn, query, 50, 0).unwrap();
    page.books.into_iter().map(|b| b.title).collect()
}

#[test]
fn bare_terms_and_fields_compile_to_sql() {
    let (_dir, conn) = setup();
    assert_eq!(titles(&conn, "dune"), vec!["Dune", "Dune Messiah"]);
    assert_eq!(titles(&conn, "herbert"), vec!["Dune", "Dune Messiah"]);
    assert_eq!(titles(&conn, "author:gibson"), vec!["Neuromancer"]);
    assert_eq!(titles(&conn, "tag:cyberpunk"), vec!["Neuromancer"]);
    assert_eq!(titles(&conn, "series:Dune"), vec!["Dune", "Dune Messiah"]);
    assert_eq!(titles(&conn, "publisher:ace").len(), 3);
    assert_eq!(titles(&conn, "comments:desert"), vec!["Dune"]);
    assert_eq!(titles(&conn, "format:EPUB"), vec!["Dune", "Dune Messiah"]);
    assert_eq!(
        titles(&conn, "title:\"Dune Messiah\""),
        vec!["Dune Messiah"]
    );
}

#[test]
fn numeric_comparisons_and_booleans_work() {
    let (_dir, conn) = setup();
    assert_eq!(titles(&conn, "rating:>=9"), vec!["Dune", "Neuromancer"]);
    assert_eq!(titles(&conn, "id:>1").len(), 2);
    assert_eq!(
        titles(&conn, "title:dune and not title:messiah"),
        vec!["Dune"]
    );
    assert_eq!(
        titles(&conn, "(tag:sci-fi or tag:cyberpunk) and rating:<10").len(),
        2
    );
    assert_eq!(titles(&conn, "\"Dune Messiah\""), vec!["Dune Messiah"]);
}

#[test]
fn custom_columns_are_searchable_by_label() {
    let (_dir, conn) = setup();
    assert_eq!(titles(&conn, "#mood:dark"), vec!["Dune"]);
    assert_eq!(titles(&conn, "#mood:hopeful"), vec!["Dune Messiah"]);
}

#[test]
fn typos_are_errors_not_empty_results() {
    let (_dir, conn) = setup();
    assert!(search_books(&conn, "nosuchfield:value", 10, 0).is_err());
    assert!(search_books(&conn, "rating:not-a-number", 10, 0).is_err());
    assert!(search_books(&conn, "title:", 10, 0).is_err());
    assert!(search_books(&conn, "#missing:value", 10, 0).is_err());
}

#[test]
fn saved_searches_round_trip_and_opening_writable_migrates() {
    let dir = tempfile::tempdir().unwrap();
    let conn = create_library(dir.path()).unwrap();
    conn.execute("DROP TABLE saved_searches", []).unwrap();
    drop(conn);

    // Opening writable brings additive tables up to date; a v1 library from
    // before this table must not need a scan or a write to gain it.
    let library = lorebook_calibre::Library::open(dir.path()).unwrap();
    assert!(lorebook_calibre::list_saved_searches(library.conn())
        .unwrap()
        .is_empty());

    let saved = lorebook_calibre::save_search(library.conn(), "Herbert", "author:herbert").unwrap();
    assert_eq!(saved.name, "Herbert");
    assert_eq!(saved.query, "author:herbert");
    assert_eq!(
        lorebook_calibre::list_saved_searches(library.conn())
            .unwrap()
            .len(),
        1
    );

    // Same name replaces the query instead of duplicating the row.
    let replaced = lorebook_calibre::save_search(library.conn(), "herbert", "author:dune").unwrap();
    assert_eq!(replaced.id, saved.id);
    assert_eq!(
        lorebook_calibre::list_saved_searches(library.conn())
            .unwrap()
            .len(),
        1
    );
    assert!(lorebook_calibre::save_search(library.conn(), "bad", "nosuchfield:x").is_err());
    assert!(lorebook_calibre::save_search(library.conn(), "  ", "title:dune").is_err());
    assert!(lorebook_calibre::delete_saved_search(library.conn(), "Herbert").unwrap());
    assert!(!lorebook_calibre::delete_saved_search(library.conn(), "Herbert").unwrap());
}

#[test]
fn facet_counts_cover_the_browser_and_hierarchy_depth() {
    let (_dir, conn) = setup();
    let authors = lorebook_calibre::facet_counts(&conn, "authors").unwrap();
    assert_eq!(authors[0].name, "Frank Herbert");
    assert_eq!(authors[0].count, 2);
    let tags = lorebook_calibre::facet_counts(&conn, "tags").unwrap();
    assert_eq!(tags[0].count, 2);
    assert_eq!(tags[0].depth, 0);

    let fantasy = ensure_tag(&conn, "Fantasy").unwrap();
    link_tag(&conn, 1, fantasy).unwrap();
    let epic = ensure_tag(&conn, "Fantasy.Epic").unwrap();
    let book = insert_book(&conn, "Hierarchy", None, None, None).unwrap();
    link_tag(&conn, book, epic).unwrap();
    let tags = lorebook_calibre::facet_counts(&conn, "tags").unwrap();
    let nested = tags.iter().find(|t| t.name == "Fantasy.Epic").unwrap();
    assert_eq!(nested.depth, 1);
    let parent = tags.iter().find(|t| t.name == "Fantasy").unwrap();
    assert_eq!(parent.depth, 0);
    assert_eq!(parent.count, 2, "parent counts the union of descendants");

    let formats = lorebook_calibre::facet_counts(&conn, "formats").unwrap();
    let epub = formats.iter().find(|f| f.name == "EPUB").unwrap();
    assert_eq!(epub.count, 2);
    assert_eq!(
        lorebook_calibre::facet_counts(&conn, "publishers").unwrap()[0].count,
        3
    );
    assert!(lorebook_calibre::facet_counts(&conn, "nope").is_err());
}

#[test]
fn saved_searches_become_virtual_libraries_with_live_counts() {
    let (_dir, conn) = setup();
    lorebook_calibre::save_search(&conn, "Herbert", "author:herbert").unwrap();
    lorebook_calibre::save_search(&conn, "Unread sci-fi", "tag:sci-fi and rating:>=8").unwrap();
    let virtuals = lorebook_calibre::virtual_libraries(&conn).unwrap();
    assert_eq!(virtuals.len(), 2);
    let herbert = virtuals.iter().find(|v| v.name == "Herbert").unwrap();
    assert_eq!(herbert.count, 2);
    let scifi = virtuals.iter().find(|v| v.name == "Unread sci-fi").unwrap();
    assert_eq!(scifi.count, 2);
}

#[test]
fn query_prefixes_resolve_saved_searches_and_search_colon() {
    let (_dir, conn) = setup();
    lorebook_calibre::save_search(&conn, "Herbert", "author:herbert").unwrap();
    let page = lorebook_calibre::search_books(&conn, "@Herbert", 50, 0).unwrap();
    assert_eq!(page.total, 2);
    let page = lorebook_calibre::search_books(&conn, "@herbert", 50, 0).unwrap();
    assert_eq!(page.total, 2, "saved search names are case-insensitive");

    let page = lorebook_calibre::search_books(&conn, "search:title:dune", 50, 0).unwrap();
    assert_eq!(page.total, 2);

    assert!(lorebook_calibre::search_books(&conn, "@nope", 50, 0).is_err());
    assert!(lorebook_calibre::search_books(&conn, "@", 50, 0).is_err());
    assert!(lorebook_calibre::search_books(&conn, "search:  ", 50, 0).is_err());
}

#[test]
fn date_fields_accept_years_and_ranges() {
    let (_dir, conn) = setup();
    conn.execute(
        "UPDATE books SET pubdate = '2020-06-01 00:00:00+00:00' WHERE id = 1",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE books SET pubdate = '2015-06-01 00:00:00+00:00' WHERE id = 2",
        [],
    )
    .unwrap();
    assert_eq!(titles(&conn, "pubdate:2020"), vec!["Dune"]);
    assert_eq!(titles(&conn, "pubdate:2010..2021").len(), 2);
    assert_eq!(titles(&conn, "pubdate:2010..2016"), vec!["Dune Messiah"]);
    assert!(lorebook_calibre::search_books(&conn, "pubdate:2020..", 50, 0).is_err());
}
