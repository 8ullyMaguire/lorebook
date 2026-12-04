//! The 10k-book performance baseline. Ignored by default because it inserts
//! ten thousand rows; run it explicitly:
//!
//!   cargo test -p lorebook-calibre --test performance -- --ignored --nocapture
//!
//! The numbers printed here are the committed baseline in
//! `docs/perf-baseline.md`. The assertion is a coarse regression gate derived
//! from that baseline, not a benchmark comparison.

use lorebook_calibre::{
    create_library, ensure_author, insert_book, link_author, list_books_page, open_library,
};
use std::time::Instant;

const BOOKS: i64 = 10_000;
/// Warm paging is milliseconds on this host; 1s catches an accidental N+1 or
/// missing index long before it becomes a user-visible regression.
const WARM_PAGE_GATE_MS: u128 = 1_000;
/// Cold open includes schema verification and additive migrations.
const COLD_OPEN_GATE_MS: u128 = 5_000;

#[test]
#[ignore = "10k fixture: run explicitly for the performance baseline"]
fn ten_thousand_books_page_within_the_committed_gate() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Perf Library");
    let conn = create_library(&path).unwrap();

    let started = Instant::now();
    {
        let tx = conn.unchecked_transaction().unwrap();
        for i in 0..BOOKS {
            let id = insert_book(&tx, &format!("Book {i:05}"), None, None, None).unwrap();
            let author = ensure_author(&tx, &format!("Author {}", i % 100)).unwrap();
            link_author(&tx, id, author).unwrap();
        }
        tx.commit().unwrap();
    }
    let insert_ms = started.elapsed().as_millis();
    let per_book_ms = insert_ms as f64 / BOOKS as f64;
    println!("insert: {BOOKS} books in {insert_ms} ms ({per_book_ms:.3} ms/book)");
    drop(conn);

    let started = Instant::now();
    let conn = open_library(&path).unwrap();
    let cold_open_ms = started.elapsed().as_millis();
    println!("cold open: {cold_open_ms} ms");

    let mut pages = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        let page = list_books_page(&conn, 100, 0).unwrap();
        pages.push(started.elapsed().as_millis());
        assert_eq!(page.len(), 100);
    }
    let warm_page_ms = *pages.iter().min().unwrap();
    let worst_page_ms = *pages.iter().max().unwrap();
    println!("warm page (100 books): best {warm_page_ms} ms, worst {worst_page_ms} ms");

    let started = Instant::now();
    let deep = list_books_page(&conn, 100, 9_900).unwrap();
    let deep_page_ms = started.elapsed().as_millis();
    assert_eq!(deep.len(), 100);
    println!("deep page offset 9900: {deep_page_ms} ms");

    assert!(
        worst_page_ms < WARM_PAGE_GATE_MS,
        "warm paging regressed: worst {worst_page_ms} ms >= {WARM_PAGE_GATE_MS} ms"
    );
    assert!(
        cold_open_ms < COLD_OPEN_GATE_MS,
        "cold open regressed: {cold_open_ms} ms >= {COLD_OPEN_GATE_MS} ms"
    );
}
