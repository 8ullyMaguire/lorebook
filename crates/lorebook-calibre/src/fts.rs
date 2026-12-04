//! FTS5 over book metadata.
//!
//! The index is additive (`book_fts`, rowid = Calibre book id). Reindexing the
//! whole library is one transaction; reindexing one book is a delete + insert
//! on the same rowid. Book *text* is not in this slice: metadata is what the
//! list and the search bar need, and EPUB/PDF text extraction lands separately.

use crate::{count_books, get_book, CalibreError, Result};
use lorebook_core::Book;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FtsStatus {
    pub indexed: i64,
    pub books: i64,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FtsHit {
    pub book: Book,
    /// FTS5 `snippet()` with `[`/`]` around matched terms. Plain text, not HTML.
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FtsPage {
    pub hits: Vec<FtsHit>,
    pub total: i64,
}

/// Ensure the virtual table exists. `additive::apply` creates it on writable
/// open; this is defensive for a connection handed in directly by a test.
pub fn ensure(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS book_fts USING fts5(
            book UNINDEXED, title, authors, series, tags, comments, publisher,
            tokenize = 'unicode61'
        );",
    )
    .map_err(|e| CalibreError::Sql(format!("create book_fts: {e}")))?;
    Ok(())
}

/// Rebuild the whole metadata index in one transaction.
pub fn rebuild(conn: &Connection) -> Result<i64> {
    ensure(conn)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM book_fts", [])?;
    tx.execute(
        "INSERT INTO book_fts (rowid, book, title, authors, series, tags, comments, publisher)
         SELECT b.id, b.id, b.title,
                coalesce(m.authors, ''), coalesce(m.series, ''), coalesce(m.tags, ''),
                coalesce(m.comments, ''), coalesce(m.publisher, '')
         FROM books b LEFT JOIN meta m ON m.id = b.id",
        [],
    )?;
    tx.commit()?;
    Ok(conn.query_row("SELECT count(*) FROM book_fts", [], |r| r.get(0))?)
}

/// Reindex one book after a metadata write. Silent if the index is absent.
pub fn index_book(conn: &Connection, book: i64) -> Result<()> {
    if !table_exists(conn)? {
        return Ok(());
    }
    conn.execute("DELETE FROM book_fts WHERE rowid = ?1", [book])?;
    conn.execute(
        "INSERT INTO book_fts (rowid, book, title, authors, series, tags, comments, publisher)
         SELECT b.id, b.id, b.title,
                coalesce(m.authors, ''), coalesce(m.series, ''), coalesce(m.tags, ''),
                coalesce(m.comments, ''), coalesce(m.publisher, '')
         FROM books b LEFT JOIN meta m ON m.id = b.id WHERE b.id = ?1",
        [book],
    )?;
    Ok(())
}

fn table_exists(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='book_fts')",
        [],
        |r| r.get(0),
    )?)
}

pub fn status(conn: &Connection) -> Result<FtsStatus> {
    let books = count_books(conn)?;
    let indexed = if table_exists(conn)? {
        conn.query_row("SELECT count(*) FROM book_fts", [], |r| r.get(0))?
    } else {
        0
    };
    Ok(FtsStatus {
        indexed,
        books,
        stale: indexed != books,
    })
}

/// Run an FTS5 query. The syntax is FTS5's (AND/OR/NOT, phrases, prefix `*`),
/// not Calibre's field grammar; the two entry points are deliberately separate.
pub fn search(conn: &Connection, query: &str, limit: i64, offset: i64) -> Result<FtsPage> {
    let query = query.trim();
    if query.is_empty() {
        return Err(CalibreError::Invalid("empty full-text search".into()));
    }
    ensure(conn)?;
    let limit = limit.clamp(1, 500);
    let offset = offset.max(0);
    let total: i64 = conn.query_row(
        "SELECT count(*) FROM book_fts WHERE book_fts MATCH ?1",
        [query],
        |r| r.get(0),
    )?;

    let ids: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT rowid, snippet(book_fts, -1, '[', ']', '…', 12)
             FROM book_fts WHERE book_fts MATCH ?1 ORDER BY rank LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(params![query, limit, offset], |r| {
            Ok((r.get(0)?, r.get::<_, String>(1)?))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };

    let mut hits = Vec::with_capacity(ids.len());
    for (id, snippet) in ids {
        if let Some(book) = get_book(conn, id)? {
            hits.push(FtsHit { book, snippet });
        }
    }
    Ok(FtsPage { hits, total })
}

/// Delete a book from the index (trash/merge). Silent if absent.
pub fn remove(conn: &Connection, book: i64) -> Result<()> {
    if table_exists(conn)? {
        conn.execute("DELETE FROM book_fts WHERE rowid = ?1", [book])?;
    }
    Ok(())
}

// --- Book text -------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextStatus {
    pub indexed: i64,
    pub books: i64,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextHit {
    pub book: Book,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextPage {
    pub hits: Vec<TextHit>,
    pub total: i64,
}

fn ensure_text(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS book_text_fts USING fts5(
            book UNINDEXED, text, tokenize = 'unicode61'
        );",
    )
    .map_err(|e| CalibreError::Sql(format!("create book_text_fts: {e}")))?;
    Ok(())
}

fn text_table_exists(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='book_text_fts')",
        [],
        |r| r.get(0),
    )?)
}

/// Replace one book's text in the index. Empty text removes it.
pub fn index_text(conn: &Connection, book: i64, text: &str) -> Result<i64> {
    ensure_text(conn)?;
    conn.execute("DELETE FROM book_text_fts WHERE rowid = ?1", [book])?;
    if !text.trim().is_empty() {
        conn.execute(
            "INSERT INTO book_text_fts (rowid, book, text) VALUES (?1, ?1, ?2)",
            params![book, text],
        )?;
    }
    Ok(text.chars().count() as i64)
}

pub fn text_status(conn: &Connection) -> Result<TextStatus> {
    let books = count_books(conn)?;
    let indexed = if text_table_exists(conn)? {
        conn.query_row("SELECT count(*) FROM book_text_fts", [], |r| r.get(0))?
    } else {
        0
    };
    Ok(TextStatus {
        indexed,
        books,
        stale: indexed != books,
    })
}

pub fn search_text(conn: &Connection, query: &str, limit: i64, offset: i64) -> Result<TextPage> {
    let query = query.trim();
    if query.is_empty() {
        return Err(CalibreError::Invalid("empty full-text search".into()));
    }
    ensure_text(conn)?;
    let limit = limit.clamp(1, 500);
    let offset = offset.max(0);
    let total: i64 = conn.query_row(
        "SELECT count(*) FROM book_text_fts WHERE book_text_fts MATCH ?1",
        [query],
        |r| r.get(0),
    )?;
    let ids: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT rowid, snippet(book_text_fts, 1, '[', ']', '…', 18)
             FROM book_text_fts WHERE book_text_fts MATCH ?1 ORDER BY rank LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(params![query, limit, offset], |r| {
            Ok((r.get(0)?, r.get::<_, String>(1)?))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    let mut hits = Vec::with_capacity(ids.len());
    for (id, snippet) in ids {
        if let Some(book) = get_book(conn, id)? {
            hits.push(TextHit { book, snippet });
        }
    }
    Ok(TextPage { hits, total })
}

pub fn remove_text(conn: &Connection, book: i64) -> Result<()> {
    if text_table_exists(conn)? {
        conn.execute("DELETE FROM book_text_fts WHERE rowid = ?1", [book])?;
    }
    Ok(())
}
