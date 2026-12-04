//! Composite columns are computed from a validated template, not stored.

use lorebook_calibre::{
    create_composite_column, create_library, custom_values, ensure_author, ensure_series,
    insert_book, link_author, list_custom_columns,
};

#[test]
fn a_composite_column_renders_the_template_for_a_book() {
    let dir = tempfile::tempdir().unwrap();
    let conn = create_library(dir.path()).unwrap();
    let book = insert_book(&conn, "Dune", None, None, None).unwrap();
    let author = ensure_author(&conn, "Frank Herbert").unwrap();
    link_author(&conn, book, author).unwrap();
    let series = ensure_series(&conn, "Dune").unwrap();
    conn.execute(
        "INSERT INTO books_series_link (book, series) VALUES (?1, ?2)",
        [book, series],
    )
    .unwrap();
    conn.execute("UPDATE books SET series_index = 2.0 WHERE id = ?1", [book])
        .unwrap();

    let id = create_composite_column(
        &conn,
        "shelf_label",
        "Shelf label",
        "{title:uppercase()} [{series_index:0>2.0f}]",
    )
    .unwrap();
    assert!(id > 0, "composite columns still get a custom_columns row");

    let columns = list_custom_columns(&conn).unwrap();
    let column = columns.iter().find(|c| c.label == "shelf_label").unwrap();
    assert_eq!(column.datatype, "composite");
    assert_eq!(
        column.template.as_deref(),
        Some("{title:uppercase()} [{series_index:0>2.0f}]")
    );

    let values = custom_values(&conn, book).unwrap();
    assert_eq!(values["shelf_label"], "DUNE [02]");

    // A bad template is refused before a row exists: a composite column whose
    // template cannot parse would be a permanently broken column.
    assert!(create_composite_column(&conn, "bad", "Bad", "{title:nosuch()}").is_err());
    assert!(create_composite_column(&conn, "bad2", "Bad", "{title").is_err());
    assert!(!list_custom_columns(&conn)
        .unwrap()
        .iter()
        .any(|c| c.label == "bad"));
}
