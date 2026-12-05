//! Composite columns are computed from a validated template, not stored.

use lorebook_calibre::{
    create_composite_column, create_custom_column, create_library, custom_values, ensure_author,
    ensure_series, insert_book, link_author, list_custom_columns, set_custom_value,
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

    create_custom_column(&conn, "word_count", "Word count", "int", false, &[]).unwrap();
    set_custom_value(&conn, book, "word_count", &serde_json::json!(1200)).unwrap();
    create_composite_column(
        &conn,
        "length",
        "Length",
        "program: first_matching_cmp($#word_count, 1000, 'short', 50000, 'medium', 'long')",
    )
    .unwrap();
    let values = custom_values(&conn, book).unwrap();
    assert_eq!(values["length"], "medium");

    // A bad template is refused before a row exists: a composite column whose
    // template cannot parse would be a permanently broken column.
    assert!(create_composite_column(&conn, "bad", "Bad", "{title:nosuch()}").is_err());
    assert!(create_composite_column(&conn, "bad2", "Bad", "{title").is_err());
    assert!(!list_custom_columns(&conn)
        .unwrap()
        .iter()
        .any(|c| c.label == "bad"));
}

#[test]
fn column_layout_orders_hides_and_renames() {
    use lorebook_calibre::{
        arrange_columns, create_custom_column, rename_custom_column, ColumnLayout,
    };

    let dir = tempfile::tempdir().unwrap();
    let conn = create_library(dir.path()).unwrap();
    for label in ["a", "b", "c"] {
        create_custom_column(
            &conn,
            label,
            label.to_uppercase().as_str(),
            "text",
            false,
            &[],
        )
        .unwrap();
    }

    arrange_columns(
        &conn,
        &[
            ColumnLayout {
                label: "c".into(),
                position: 1,
                hidden: false,
            },
            ColumnLayout {
                label: "a".into(),
                position: 2,
                hidden: false,
            },
            ColumnLayout {
                label: "b".into(),
                position: 3,
                hidden: true,
            },
        ],
    )
    .unwrap();
    let columns = list_custom_columns(&conn).unwrap();
    let labels: Vec<&str> = columns.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, vec!["c", "a", "b"]);
    assert!(columns[2].hidden);
    assert_eq!(columns[0].position, 1);

    // A bad label aborts the whole arrangement, including the valid entry
    // before it.
    assert!(arrange_columns(
        &conn,
        &[
            ColumnLayout {
                label: "a".into(),
                position: 9,
                hidden: true
            },
            ColumnLayout {
                label: "missing".into(),
                position: 10,
                hidden: false
            },
        ],
    )
    .is_err());
    let columns = list_custom_columns(&conn).unwrap();
    assert!(!columns.iter().find(|c| c.label == "a").unwrap().hidden);

    rename_custom_column(&conn, "b", "Bee").unwrap();
    assert_eq!(
        list_custom_columns(&conn)
            .unwrap()
            .iter()
            .find(|c| c.label == "b")
            .unwrap()
            .name,
        "Bee"
    );
    assert!(rename_custom_column(&conn, "missing", "X").is_err());
    assert!(rename_custom_column(&conn, "b", "  ").is_err());
}

#[test]
fn a_composite_loop_renders_a_multi_value_field() {
    let dir = tempfile::tempdir().unwrap();
    let conn = create_library(dir.path()).unwrap();
    let book = insert_book(&conn, "Dune", None, None, None).unwrap();
    for tag in ["Space Opera", "Adventure"] {
        conn.execute("INSERT INTO tags (name) VALUES (?1)", [tag])
            .unwrap();
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO books_tags_link (book, tag) VALUES (?1, ?2)",
            [book, id],
        )
        .unwrap();
    }
    create_composite_column(
        &conn,
        "tag_line",
        "Tag line",
        "program:\n\tfor tag in $tags:\n\t\t$tag & ' / '\n\trof",
    )
    .unwrap();
    let values = custom_values(&conn, book).unwrap();
    assert_eq!(values["tag_line"], "Space Opera / Adventure / ");
}
