use lorebook_calibre::{create_library, get_reading_state, set_reading_state};

#[test]
fn reading_state_round_trips_per_format_and_device_and_rejects_bad_fractions() {
    let dir = tempfile::tempdir().unwrap();
    let conn = create_library(dir.path()).unwrap();
    conn.execute("INSERT INTO books (title) VALUES ('Dune')", [])
        .unwrap();
    let book = conn.last_insert_rowid();

    assert!(get_reading_state(&conn, book, "EPUB", "laptop")
        .unwrap()
        .is_none());
    let written = set_reading_state(&conn, book, "EPUB", "laptop", "epubcfi(/6/4)", 0.42).unwrap();
    assert_eq!(written.book, book);
    assert_eq!(written.pos_frac, 0.42);
    assert!(!written.epoch.is_empty());

    // A second device has its own position.
    set_reading_state(&conn, book, "EPUB", "phone", "", 0.1).unwrap();
    assert_eq!(
        get_reading_state(&conn, book, "EPUB", "laptop")
            .unwrap()
            .unwrap()
            .pos_frac,
        0.42
    );
    assert_eq!(
        get_reading_state(&conn, book, "EPUB", "phone")
            .unwrap()
            .unwrap()
            .pos_frac,
        0.1
    );

    // Updating the same key moves it rather than duplicating.
    set_reading_state(&conn, book, "EPUB", "laptop", "epubcfi(/6/8)", 0.8).unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM reading_state", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(
        get_reading_state(&conn, book, "EPUB", "laptop")
            .unwrap()
            .unwrap()
            .cfi,
        "epubcfi(/6/8)"
    );

    assert!(set_reading_state(&conn, book, "EPUB", "laptop", "", 1.5).is_err());
    assert!(set_reading_state(&conn, book, "EPUB", "laptop", "", -0.1).is_err());
    assert!(set_reading_state(&conn, book, "EPUB", "laptop", "", f64::NAN).is_err());
    assert!(set_reading_state(&conn, 9999, "EPUB", "laptop", "", 0.5).is_err());
    assert!(set_reading_state(&conn, book, "EPUB", "  ", "", 0.5).is_err());
}
