//! FTS5 metadata index: rebuild, snippets, status and single-book refresh.

use lorebook_calibre::{
    create_library, ensure_author, ensure_tag, fts, insert_book, link_author, link_tag, set_comment,
};

fn library() -> (tempfile::TempDir, rusqlite::Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = create_library(dir.path()).unwrap();
    let dune = insert_book(&conn, "Dune", None, None, None).unwrap();
    let messiah = insert_book(&conn, "Dune Messiah", None, None, None).unwrap();
    let other = insert_book(&conn, "Neuromancer", None, None, None).unwrap();
    let herbert = ensure_author(&conn, "Frank Herbert").unwrap();
    let gibson = ensure_author(&conn, "William Gibson").unwrap();
    let scifi = ensure_tag(&conn, "science fiction").unwrap();
    let cyber = ensure_tag(&conn, "cyberpunk").unwrap();
    link_author(&conn, dune, herbert).unwrap();
    link_author(&conn, messiah, herbert).unwrap();
    link_author(&conn, other, gibson).unwrap();
    link_tag(&conn, dune, scifi).unwrap();
    link_tag(&conn, messiah, scifi).unwrap();
    link_tag(&conn, other, cyber).unwrap();
    set_comment(&conn, dune, "A desert planet and a prophecy").unwrap();
    set_comment(&conn, other, "Cyberspace and artificial intelligence").unwrap();
    (dir, conn)
}

#[test]
fn fts_rebuilds_searches_with_snippets_and_reports_staleness() {
    let (_dir, conn) = library();
    let before = fts::status(&conn).unwrap();
    assert_eq!(
        before,
        fts::FtsStatus {
            indexed: 0,
            books: 3,
            stale: true
        }
    );

    assert_eq!(fts::rebuild(&conn).unwrap(), 3);
    let status = fts::status(&conn).unwrap();
    assert_eq!(
        status,
        fts::FtsStatus {
            indexed: 3,
            books: 3,
            stale: false
        }
    );

    let page = fts::search(&conn, "dune", 10, 0).unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.hits.len(), 2);
    assert!(page.hits[0].snippet.contains("[Dune]"));

    assert_eq!(fts::search(&conn, "herbert", 10, 0).unwrap().total, 2);
    assert_eq!(fts::search(&conn, "desert", 10, 0).unwrap().total, 1);
    assert_eq!(
        fts::search(&conn, "dune AND messiah", 10, 0).unwrap().total,
        1
    );
    assert_eq!(
        fts::search(&conn, "\"science fiction\"", 10, 0)
            .unwrap()
            .total,
        2
    );
    assert!(fts::search(&conn, "", 10, 0).is_err());

    let extra = insert_book(&conn, "Dune Encyclopedia", None, None, None).unwrap();
    let stale = fts::status(&conn).unwrap();
    assert!(stale.stale, "an unindexed insert must show as stale");
    fts::index_book(&conn, extra).unwrap();
    assert!(!fts::status(&conn).unwrap().stale);
    assert_eq!(fts::search(&conn, "encyclopedia", 10, 0).unwrap().total, 1);

    fts::remove(&conn, extra).unwrap();
    assert_eq!(fts::status(&conn).unwrap().indexed, 3);
}
