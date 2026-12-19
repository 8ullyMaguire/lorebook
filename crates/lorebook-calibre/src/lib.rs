//! Calibre `metadata.db` interop.
//!
//! The interop guarantee (spec §4): Calibre's own tables — `books`, `authors`,
//! `tags`, `series`, `publishers`, `languages`, the `books_*_link` tables,
//! `ratings`, `comments`, `identifiers`, `custom_columns` and its per-column
//! value tables — are read and written **in place, unmodified**. New tables are
//! additive and namespaced. We never `ALTER` a Calibre table, because a schema
//! Calibre cannot read is not an interop guarantee.
//!
//! This is written against a real Calibre 9.15 `metadata.db`, not against
//! documentation. `fixtures/` holds a generated library and the test suite
//! reads it, so a Calibre upgrade that moves a column fails here rather than
//! silently in someone's library.
//!
//! Calibre's quirks that matter and are handled here:
//!
//! * `books.timestamp` / `pubdate` are text timestamps, not epoch integers.
//! * The `data` table is an all-JSON blob table with column ids, not a schema.
//! * Book format *names* live in `data` (id 0), not in a column on `books`.
//! * `books` has insert/delete triggers maintaining `books_pages_link` and
//!   cleaning up link rows, so we must not duplicate that work or we will
//!   fight the trigger.

use lorebook_core::{Author, Book, BookSource, Identifier, SourceKind, SourceState, Tag};
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub mod additive;
pub mod error;
pub mod fts;
pub mod functions;
pub mod opf;
pub mod search;

pub use additive::{apply as migrate, is_applied};
pub use error::{CalibreError, Result};
pub use fts::{FtsHit, FtsPage, FtsStatus};
pub use opf::{apply_opf, find_by_uuid, from_opf, to_opf, OpfBook};
pub use search::{
    delete_saved_search, facet_counts, list_saved_searches, save_search, search_books,
    virtual_libraries, FacetCount, SavedSearch, SearchPage, VirtualLibrary,
};

/// Open an existing Calibre library, read-write.
///
/// Read-write is the default because the desktop app edits. [`open_library_read_only`]
/// is the explicit mode for a NAS, a borrowed library or a "look, don't touch"
/// session; it never applies the additive schema and SQLite itself refuses
/// every write.
pub fn open_library(path: &Path) -> Result<Connection> {
    let db = path.join("metadata.db");
    if !db.exists() {
        return Err(CalibreError::NotALibrary(path.to_path_buf()));
    }
    let conn = Connection::open(&db)
        .map_err(|e| CalibreError::Sql(format!("open {}: {e}", db.display())))?;

    // Calibre writes with WAL. Matching it keeps concurrent access (a running
    // Calibre alongside this app) working instead of producing lock errors.
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "foreign_keys", "ON");
    conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MILLIS))
        .map_err(|e| CalibreError::Sql(format!("busy_timeout: {e}")))?;
    // Calibre's own triggers call title_sort()/uuid4(). Without these
    // registered, every insert fails with "no such function". See
    // `functions` for why this is unavoidable and what it costs.
    functions::register(&conn)
        .map_err(|e| CalibreError::Sql(format!("register calibre functions: {e}")))?;
    verify_schema(&conn)?;
    Ok(conn)
}

/// Open a Calibre library without the ability to write.
///
/// The connection is opened with `SQLITE_OPEN_READ_ONLY`, so the guarantee is
/// SQLite's, not a convention in this crate. The additive Lorebook tables are
/// not applied: a read-only library must not be mutated just by being opened.
/// Calibre's SQL functions are still registered because the `meta` view calls
/// `sortconcat()` even on a read.
pub fn open_library_read_only(path: &Path) -> Result<Connection> {
    let db = path.join("metadata.db");
    if !db.exists() {
        return Err(CalibreError::NotALibrary(path.to_path_buf()));
    }
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| CalibreError::Sql(format!("open {} read-only: {e}", db.display())))?;

    // A read-only connection cannot change journal_mode; WAL is a property of
    // the library, and setting it here would fail. `query_only` is a second
    // lock at the SQLite layer and documents intent for anyone reading the code.
    let _ = conn.pragma_update(None, "query_only", "ON");
    let _ = conn.pragma_update(None, "foreign_keys", "ON");
    conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MILLIS))
        .map_err(|e| CalibreError::Sql(format!("busy_timeout: {e}")))?;
    functions::register(&conn)
        .map_err(|e| CalibreError::Sql(format!("register calibre functions: {e}")))?;
    verify_schema(&conn)?;
    Ok(conn)
}

/// How long a lock wait is allowed before SQLite returns `SQLITE_BUSY`.
///
/// Calibre's own default is 15s in its GUI; five seconds is long enough for a
/// competing writer to commit and short enough that a genuinely held lock
/// surfaces as an error instead of a frozen window.
pub const BUSY_TIMEOUT_MILLIS: u64 = 5_000;

/// Create a new, empty library that Calibre can open.
///
/// Produces the subset of Calibre's schema this app touches, matching
/// Calibre 9.15's shape. The aim is that `calibre` itself can open the result;
/// the test suite asserts that by having a real Calibre read a library we made.
pub fn create_library(path: &Path) -> Result<Connection> {
    std::fs::create_dir_all(path)
        .map_err(|e| CalibreError::Io(format!("create {}: {e}", path.display())))?;
    let db = path.join("metadata.db");
    let conn = Connection::open(&db)
        .map_err(|e| CalibreError::Sql(format!("create {}: {e}", db.display())))?;
    // WAL is an optimisation here, not a requirement, and creating it on a
    // brand-new empty file can fail transiently (notably under parallel tests,
    // where several fresh databases set the pragma at once). `open_library`
    // already treats this as best-effort; creating a library must not be the
    // stricter of the two, or the same library is un-creatable under load.
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "foreign_keys", "ON");
    conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MILLIS))
        .map_err(|e| CalibreError::Sql(format!("busy_timeout: {e}")))?;
    functions::register(&conn)
        .map_err(|e| CalibreError::Sql(format!("register calibre functions: {e}")))?;

    // `calibre_schema.sql` is extracted verbatim from `sqlite_master`, so its
    // statements are bare `CREATE TABLE`/`CREATE TRIGGER` with no
    // `IF NOT EXISTS`. Running it against a database that already has the
    // schema therefore fails on the first existing object.
    //
    // The rest of this function is already idempotent (see the `INSERT OR
    // REPLACE` and read-or-create `library_id` below), so re-creating a library
    // that exists has to work too: the app calls `create_library` when the user
    // picks a directory, and a directory that already holds a Calibre library is
    // a normal thing to point at.
    //
    // A genuinely broken statement still surfaces here as an error — this only
    // tolerates "already exists", not any other failure.
    init_schema(&conn)?;

    // Calibre keys its preferences on a library id; without one it treats the
    // library as uninitialised and re-runs its own setup over our work.
    let library_id: String = conn
        .query_row("SELECT uuid FROM library_id WHERE id = 1", [], |r| r.get(0))
        .optional()
        .map_err(|e| CalibreError::Sql(format!("read library_id: {e}")))?
        .unwrap_or_default();
    let library_uuid = if library_id.is_empty() {
        new_uuid()
    } else {
        library_id
    };
    conn.execute(
        "INSERT OR REPLACE INTO library_id (id, uuid) VALUES (1, ?1)",
        params![library_uuid],
    )
    .map_err(|e| CalibreError::Sql(format!("write library_id: {e}")))?;

    // Calibre reads this to decide whether the library needs migrating. Left
    // at 0, Calibre would treat our fresh library as ancient and rewrite it.
    conn.pragma_update(None, "user_version", CALIBRE_USER_VERSION)
        .map_err(|e| CalibreError::Sql(format!("pragma user_version: {e}")))?;

    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| CalibreError::Sql(format!("pragma foreign_keys: {e}")))?;

    // Our own tables, so a library we create is immediately usable.
    additive::apply(&conn)?;
    Ok(conn)
}

/// A random v4-shaped uuid, without pulling in a uuid crate for one call.
fn new_uuid() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    // Mix so two calls in the same nanosecond differ.
    let mut state = nanos ^ (pid << 32) ^ 0x9E37_79B9_7F4A_7C15;
    let mut bytes = [0u8; 16];
    for b in bytes.iter_mut() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *b = (state >> 24) as u8;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // variant 1
    let h = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// Fail early, and specifically, if the database is not a Calibre library.
///
/// Checking up front means a wrong path produces "this is not a Calibre
/// library" rather than a confusing "no such table: books" from the first
/// query.
pub fn verify_schema(conn: &Connection) -> Result<()> {
    // Calibre records its DB schema version in PRAGMA user_version, not in a
    // table. `meta` is a VIEW over books, not a key/value table, and
    // `preferences` is (id, key, val) — all three are plausible-looking wrong
    // answers, and picking one means "no such column" on every open.
    let user_version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| CalibreError::Sql(format!("read user_version: {e}")))?;

    // A Calibre library always has a populated books table. Checking that is
    // what actually distinguishes it from any other sqlite file.
    let has_books: bool = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='books'",
            [],
            |r| r.get::<_, i64>(0).map(|n| n > 0),
        )
        .unwrap_or(false);

    if has_books && user_version > 0 {
        // D8: support the current schema and the v27 fixture. Older layouts
        // are refused with advice rather than read through queries written
        // for a different column set; Calibre itself upgrades them.
        if user_version < MINIMUM_SCHEMA_VERSION {
            return Err(CalibreError::UnsupportedSchema {
                found: user_version,
                minimum: MINIMUM_SCHEMA_VERSION,
            });
        }
        tracing::info!(schema = user_version, "opened Calibre library");
        Ok(())
    } else {
        Err(CalibreError::NotACalibreSchema)
    }
}

/// The Calibre DB schema version (`PRAGMA user_version`).
pub fn calibre_schema_version(conn: &Connection) -> Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| CalibreError::Sql(format!("read user_version: {e}")))
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// List every book, with authors, tags, series and formats resolved.
///
/// One connection, prepared statements reused per page — the book list is the
/// app's home screen and is hit on every navigation.
pub fn list_books(conn: &Connection) -> Result<Vec<Book>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, title, sort, timestamp, pubdate, series_index,
                    author_sort, uuid, has_cover
             FROM books ORDER BY sort COLLATE NOCASE, title COLLATE NOCASE",
        )
        .map_err(|e| CalibreError::Sql(format!("prepare books: {e}")))?;

    let authors = authors_by_book(conn)?;
    let tags = tags_by_book(conn)?;
    let series = series_by_book(conn)?;

    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, f64>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<bool>>(8)?.unwrap_or(false),
            ))
        })
        .map_err(|e| CalibreError::Sql(format!("query books: {e}")))?;

    let mut out = Vec::new();
    for row in rows {
        let (id, title, sort, timestamp, pubdate, series_index, author_sort, uuid, has_cover) =
            row.map_err(|e| CalibreError::Sql(format!("read book row: {e}")))?;
        out.push(Book {
            id,
            title,
            sort,
            author_sort,
            timestamp: parse_calibre_time(timestamp.as_deref()),
            pubdate: parse_calibre_time(pubdate.as_deref()),
            series_index,
            uuid,
            has_cover,
            sources: list_sources(conn, id)?,
            authors: authors.get(&id).cloned().unwrap_or_default(),
            tags: tags.get(&id).cloned().unwrap_or_default(),
            series: series.get(&id).cloned(),
        });
    }
    Ok(out)
}

/// One book, or `None` if the id is unknown.
pub fn get_book(conn: &Connection, id: i64) -> Result<Option<Book>> {
    let row = conn
        .query_row(
            "SELECT id, title, sort, timestamp, pubdate, series_index,
                    author_sort, uuid, has_cover
             FROM books WHERE id = ?1",
            params![id],
            |r| {
                Ok(Book {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    sort: r.get(2)?,
                    author_sort: r.get(6)?,
                    timestamp: parse_calibre_time(r.get::<_, Option<String>>(3)?.as_deref()),
                    pubdate: parse_calibre_time(r.get::<_, Option<String>>(4)?.as_deref()),
                    series_index: r.get(5)?,
                    uuid: r.get(7)?,
                    has_cover: r.get::<_, Option<bool>>(8)?.unwrap_or(false),
                    sources: Vec::new(),
                    authors: Vec::new(),
                    tags: Vec::new(),
                    series: None,
                })
            },
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("get book {id}: {e}")))?;

    let Some(mut book) = row else {
        return Ok(None);
    };
    book.sources = list_sources(conn, id)?;
    book.authors = author_names_for(conn, id)?;
    book.tags = tag_names_for(conn, id)?;
    book.series = series_for(conn, id)?;
    Ok(Some(book))
}

/// A book's extended metadata, in the shape the editor reads and writes.
///
/// Kept separate from [`Book`] because these fields live in Calibre's link
/// tables rather than on `books`, and a list view should not pay for them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookMetadata {
    pub publisher: Option<String>,
    pub languages: Vec<String>,
    pub identifiers: Vec<MetadataIdentifier>,
    pub comments: Option<String>,
    /// Calibre's own `books.last_modified` text, used for optimistic
    /// concurrency: an edit carries the value it read, and a mismatch is
    /// refused rather than overwriting a concurrent change.
    pub last_modified: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataIdentifier {
    pub scheme: String,
    pub value: String,
}

/// A partial edit. `None` leaves a field alone; an empty string or an empty
/// list clears it. This is the one place that distinction is defined.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookEdit {
    pub title: Option<String>,
    /// `Some(vec![])` clears every author.
    pub authors: Option<Vec<String>>,
    /// `Some("")` clears the series.
    pub series: Option<String>,
    pub series_index: Option<f64>,
    /// `Some(vec![])` clears every tag.
    pub tags: Option<Vec<String>>,
    /// `Some("")` clears the publisher.
    pub publisher: Option<String>,
    /// `Some(vec![])` clears every language.
    pub languages: Option<Vec<String>>,
    /// The complete identifier set; `Some(vec![])` clears it.
    pub identifiers: Option<Vec<MetadataIdentifier>>,
    /// `Some("")` clears the description.
    pub comments: Option<String>,
    /// The `lastModified` value the editor read. A mismatch refuses the write.
    pub expected_modified: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BulkEdit {
    pub add_tags: Vec<String>,
    pub remove_tags: Vec<String>,
    /// `Some("")` clears the publisher; `None` leaves it alone.
    pub set_publisher: Option<String>,
    /// `Some("")` clears the series; `None` leaves it alone.
    pub set_series: Option<String>,
    pub series_index: Option<f64>,
    pub add_languages: Vec<String>,
    pub remove_languages: Vec<String>,
}

/// Apply one set of tag/publisher/series/language changes to many books.
///
/// Every id is checked inside one `BEGIN IMMEDIATE` transaction before the
/// first write, so an unknown id refuses the whole batch rather than leaving
/// half the selection edited. Add and remove lists are normalised and a value
/// in both is refused instead of silently picking one.
pub fn bulk_update_metadata(conn: &Connection, books: &[i64], edit: &BulkEdit) -> Result<usize> {
    fn clean(values: &[String], what: &str) -> Result<Vec<String>> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for value in values {
            let value = value.trim();
            if value.is_empty() {
                return Err(CalibreError::Invalid(format!("{what} is empty")));
            }
            if seen.insert(value.to_lowercase()) {
                out.push(value.to_string());
            }
        }
        Ok(out)
    }

    let add_tags = clean(&edit.add_tags, "tag")?;
    let remove_tags = clean(&edit.remove_tags, "tag")?;
    let conflicts: Vec<&String> = add_tags
        .iter()
        .filter(|tag| {
            remove_tags
                .iter()
                .any(|other| other.eq_ignore_ascii_case(tag))
        })
        .collect();
    if !conflicts.is_empty() {
        return Err(CalibreError::Invalid(format!(
            "tag {:?} is both added and removed",
            conflicts[0]
        )));
    }
    let add_languages = clean(&edit.add_languages, "language")?;
    let remove_languages = clean(&edit.remove_languages, "language")?;
    let language_conflicts: Vec<&String> = add_languages
        .iter()
        .filter(|code| {
            remove_languages
                .iter()
                .any(|other| other.eq_ignore_ascii_case(code))
        })
        .collect();
    if !language_conflicts.is_empty() {
        return Err(CalibreError::Invalid(format!(
            "language {:?} is both added and removed",
            language_conflicts[0]
        )));
    }
    if let Some(index) = edit.series_index {
        if !index.is_finite() || index < 0.0 {
            return Err(CalibreError::Invalid(
                "series index must be a non-negative number".into(),
            ));
        }
    }

    let mut ids = Vec::new();
    for id in books {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    if ids.is_empty() {
        return Ok(0);
    }

    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(|e| CalibreError::Sql(format!("begin bulk edit: {e}")))?;
    for id in &ids {
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM books WHERE id = ?1)",
                params![id],
                |r| r.get(0),
            )
            .map_err(|e| CalibreError::Sql(format!("check book {id}: {e}")))?;
        if !exists {
            return Err(CalibreError::Invalid(format!("book {id} does not exist")));
        }
    }

    for id in &ids {
        for tag in &add_tags {
            let tag_id = ensure_tag(&tx, tag)?;
            link_tag(&tx, *id, tag_id)?;
        }
        for tag in &remove_tags {
            tx.execute(
                "DELETE FROM books_tags_link
                 WHERE book = ?1 AND tag = (SELECT id FROM tags WHERE name = ?2)",
                params![id, tag],
            )
            .map_err(|e| CalibreError::Sql(format!("remove tag from {id}: {e}")))?;
        }

        if let Some(publisher) = edit.set_publisher.as_deref() {
            tx.execute(
                "DELETE FROM books_publishers_link WHERE book = ?1",
                params![id],
            )
            .map_err(|e| CalibreError::Sql(format!("clear publisher of {id}: {e}")))?;
            let publisher = publisher.trim();
            if !publisher.is_empty() {
                let publisher_id = ensure_publisher(&tx, publisher)?;
                link_publisher(&tx, *id, publisher_id)?;
            }
        }

        if let Some(series) = edit.set_series.as_deref() {
            tx.execute("DELETE FROM books_series_link WHERE book = ?1", params![id])
                .map_err(|e| CalibreError::Sql(format!("clear series of {id}: {e}")))?;
            let series = series.trim();
            if !series.is_empty() {
                let series_id = ensure_series(&tx, series)?;
                let index = edit.series_index.unwrap_or(1.0);
                tx.execute(
                    "INSERT INTO books_series_link (book, series) VALUES (?1, ?2)",
                    params![id, series_id],
                )
                .map_err(|e| CalibreError::Sql(format!("set series of {id}: {e}")))?;
                tx.execute(
                    "UPDATE books SET series_index = ?2 WHERE id = ?1",
                    params![id, index],
                )
                .map_err(|e| CalibreError::Sql(format!("set series index of {id}: {e}")))?;
            } else {
                tx.execute(
                    "UPDATE books SET series_index = 1.0 WHERE id = ?1",
                    params![id],
                )
                .map_err(|e| CalibreError::Sql(format!("reset series index of {id}: {e}")))?;
            }
        }

        for code in &add_languages {
            let language = ensure_language(&tx, code)?;
            link_language(&tx, *id, language)?;
        }
        for code in &remove_languages {
            tx.execute(
                "DELETE FROM books_languages_link
                 WHERE book = ?1 AND lang_code = (SELECT id FROM languages WHERE lang_code = ?2)",
                params![id, code],
            )
            .map_err(|e| CalibreError::Sql(format!("remove language from {id}: {e}")))?;
        }

        tx.execute(
            "UPDATE books SET last_modified = strftime('%Y-%m-%d %H:%M:%f','now')
             WHERE id = ?1",
            params![id],
        )
        .map_err(|e| CalibreError::Sql(format!("touch book {id}: {e}")))?;
        mark_dirty(&tx, *id)?;
    }
    tx.commit()
        .map_err(|e| CalibreError::Sql(format!("commit bulk edit: {e}")))?;
    Ok(ids.len())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrashPayload {
    title: String,
    authors: Vec<String>,
    tags: Vec<String>,
    series: Option<String>,
    series_index: f64,
    publisher: Option<String>,
    languages: Vec<String>,
    identifiers: Vec<MetadataIdentifier>,
    comments: Option<String>,
    path: String,
    has_cover: bool,
    pubdate: Option<String>,
    timestamp: Option<String>,
    uuid: Option<String>,
}

/// One row of `library.trash`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashEntry {
    pub trash_id: i64,
    pub book_id: i64,
    pub title: String,
    pub authors: Vec<String>,
    pub trashed_at: String,
    pub has_files: bool,
}

fn safe_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        "Unknown".into()
    } else {
        cleaned.chars().take(120).collect()
    }
}

fn read_trash_payload(conn: &Connection, id: i64) -> Result<TrashPayload> {
    let (title, series_index, has_cover, path, pubdate, timestamp, uuid): (
        String,
        f64,
        bool,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = conn
        .query_row(
            "SELECT title, series_index, has_cover, path, pubdate, timestamp, uuid
             FROM books WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, i64>(2)? != 0,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("book {id}: {e}")))?
        .ok_or_else(|| CalibreError::Invalid(format!("book {id} does not exist")))?;

    let mut stmt = conn
        .prepare(
            "SELECT a.name FROM books_authors_link l JOIN authors a ON a.id = l.author
             WHERE l.book = ?1 ORDER BY l.id",
        )
        .map_err(|e| CalibreError::Sql(format!("authors of {id}: {e}")))?;
    let authors = stmt
        .query_map(params![id], |r| r.get::<_, String>(0))
        .map_err(|e| CalibreError::Sql(format!("authors of {id}: {e}")))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| CalibreError::Sql(format!("authors of {id}: {e}")))?;

    let mut stmt = conn
        .prepare(
            "SELECT t.name FROM books_tags_link l JOIN tags t ON t.id = l.tag
             WHERE l.book = ?1 ORDER BY t.name",
        )
        .map_err(|e| CalibreError::Sql(format!("tags of {id}: {e}")))?;
    let tags = stmt
        .query_map(params![id], |r| r.get::<_, String>(0))
        .map_err(|e| CalibreError::Sql(format!("tags of {id}: {e}")))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| CalibreError::Sql(format!("tags of {id}: {e}")))?;

    let series: Option<String> = conn
        .query_row(
            "SELECT s.name FROM books_series_link l JOIN series s ON s.id = l.series
             WHERE l.book = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("series of {id}: {e}")))?;

    let metadata = get_book_metadata(conn, id)?
        .ok_or_else(|| CalibreError::Invalid(format!("book {id} does not exist")))?;

    Ok(TrashPayload {
        title,
        authors,
        tags,
        series,
        series_index,
        publisher: metadata.publisher,
        languages: metadata.languages,
        identifiers: metadata.identifiers,
        comments: metadata.comments,
        path,
        has_cover,
        pubdate,
        timestamp,
        uuid,
    })
}

/// Move books into `{library}/.lorebook-trash/` and remove their Calibre rows
/// in one transaction.
///
/// Files move first so a database failure can be answered by moving them back;
/// the transaction then deletes the rows and records the payload. A book whose
/// `books.path` is empty (a reference import) has no files to move and is
/// restored as metadata only.
pub fn trash_books(conn: &Connection, library_root: &Path, books: &[i64]) -> Result<usize> {
    let mut ids = Vec::new();
    for id in books {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    if ids.is_empty() {
        return Ok(0);
    }

    let trash_root = library_root.join(".lorebook-trash");
    let mut moved: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    let result = (|| -> Result<usize> {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
            .map_err(|e| CalibreError::Sql(format!("begin trash: {e}")))?;
        for id in &ids {
            let payload = read_trash_payload(&tx, *id)?;
            let mut dir = String::new();
            if !payload.path.trim().is_empty() {
                let relative = Path::new(&payload.path);
                if relative.is_absolute()
                    || relative
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return Err(CalibreError::Invalid(format!(
                        "book {id} has an unsafe path {:?}",
                        payload.path
                    )));
                }
                let source = library_root.join(relative);
                if source.exists() {
                    std::fs::create_dir_all(&trash_root)
                        .map_err(|e| CalibreError::Io(format!("create trash: {e}")))?;
                    let stamp = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_err(|e| CalibreError::Io(format!("clock: {e}")))?
                        .as_millis();
                    let mut name = format!("{id}-{stamp}");
                    let mut n = 0;
                    while trash_root.join(&name).exists() {
                        n += 1;
                        name = format!("{id}-{stamp}-{n}");
                    }
                    let dest = trash_root.join(&name);
                    std::fs::rename(&source, &dest).map_err(|e| {
                        CalibreError::Io(format!("move {} to trash: {e}", source.display()))
                    })?;
                    moved.push((source, dest));
                    dir = name;
                }
            }
            tx.execute(
                "INSERT INTO book_trash (book_id, dir, payload) VALUES (?1, ?2, ?3)",
                params![
                    id,
                    dir,
                    serde_json::to_string(&payload).map_err(|e| {
                        CalibreError::Invalid(format!("serialise book {id}: {e}"))
                    })?
                ],
            )
            .map_err(|e| CalibreError::Sql(format!("record trash of {id}: {e}")))?;
            let _ = fts::remove(&tx, *id);
            tx.execute("DELETE FROM books WHERE id = ?1", params![id])
                .map_err(|e| CalibreError::Sql(format!("delete book {id}: {e}")))?;
        }
        tx.commit()
            .map_err(|e| CalibreError::Sql(format!("commit trash: {e}")))?;
        Ok(ids.len())
    })();

    if result.is_err() {
        for (source, dest) in moved.iter().rev() {
            let _ = std::fs::rename(dest, source);
        }
    }
    result
}

/// List trashed books, newest first.
pub fn list_trash(conn: &Connection) -> Result<Vec<TrashEntry>> {
    let mut stmt = conn
        .prepare("SELECT trash_id, book_id, trashed_at, dir, payload FROM book_trash ORDER BY trash_id DESC")
        .map_err(|e| CalibreError::Sql(format!("prepare trash: {e}")))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| CalibreError::Sql(format!("list trash: {e}")))?;
    let mut out = Vec::new();
    for row in rows {
        let (trash_id, book_id, trashed_at, dir, payload) =
            row.map_err(|e| CalibreError::Sql(format!("trash row: {e}")))?;
        let payload: TrashPayload = serde_json::from_str(&payload)
            .map_err(|e| CalibreError::Invalid(format!("trash {trash_id} payload: {e}")))?;
        out.push(TrashEntry {
            trash_id,
            book_id,
            title: payload.title,
            authors: payload.authors,
            trashed_at,
            has_files: !dir.is_empty(),
        });
    }
    Ok(out)
}

/// Restore trashed books into new Calibre rows and move their directories back.
pub fn restore_books(
    conn: &Connection,
    library_root: &Path,
    trash_ids: &[i64],
) -> Result<Vec<i64>> {
    let mut ids = Vec::new();
    for id in trash_ids {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let trash_root = library_root.join(".lorebook-trash");
    let mut moved: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    let result = (|| -> Result<Vec<i64>> {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
            .map_err(|e| CalibreError::Sql(format!("begin restore: {e}")))?;
        let mut restored = Vec::new();
        for trash_id in &ids {
            let (dir, raw): (String, String) = tx
                .query_row(
                    "SELECT dir, payload FROM book_trash WHERE trash_id = ?1",
                    params![trash_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| CalibreError::Sql(format!("read trash {trash_id}: {e}")))?
                .ok_or_else(|| CalibreError::Invalid(format!("trash {trash_id} does not exist")))?;
            let payload: TrashPayload = serde_json::from_str(&raw)
                .map_err(|e| CalibreError::Invalid(format!("trash {trash_id} payload: {e}")))?;

            let new_id = insert_book(&tx, &payload.title, None, None, None)?;
            let author = payload
                .authors
                .first()
                .map(String::as_str)
                .unwrap_or("Unknown");
            let new_path = if dir.is_empty() {
                String::new()
            } else {
                format!(
                    "{}/{} ({})",
                    safe_component(author),
                    safe_component(&payload.title),
                    new_id
                )
            };

            if !dir.is_empty() {
                let source = trash_root.join(&dir);
                let dest = library_root.join(&new_path);
                if dest.exists() {
                    return Err(CalibreError::Invalid(format!(
                        "restore target {} already exists",
                        dest.display()
                    )));
                }
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        CalibreError::Io(format!("create {}: {e}", parent.display()))
                    })?;
                }
                std::fs::rename(&source, &dest)
                    .map_err(|e| CalibreError::Io(format!("restore {}: {e}", source.display())))?;
                moved.push((dest, source));
            }

            tx.execute(
                "UPDATE books SET path = ?2, has_cover = ?3, series_index = ?4,
                                  pubdate = COALESCE(?5, pubdate),
                                  timestamp = COALESCE(?6, timestamp),
                                  uuid = COALESCE(?7, uuid)
                 WHERE id = ?1",
                params![
                    new_id,
                    new_path,
                    i64::from(payload.has_cover),
                    payload.series_index,
                    payload.pubdate,
                    payload.timestamp,
                    payload.uuid
                ],
            )
            .map_err(|e| CalibreError::Sql(format!("restore book {new_id}: {e}")))?;

            for author in &payload.authors {
                let author_id = ensure_author(&tx, author)?;
                link_author(&tx, new_id, author_id)?;
            }
            for tag in &payload.tags {
                let tag_id = ensure_tag(&tx, tag)?;
                link_tag(&tx, new_id, tag_id)?;
            }
            if let Some(publisher) = payload.publisher.as_deref() {
                if !publisher.trim().is_empty() {
                    let publisher_id = ensure_publisher(&tx, publisher)?;
                    link_publisher(&tx, new_id, publisher_id)?;
                }
            }
            if let Some(series) = payload.series.as_deref() {
                if !series.trim().is_empty() {
                    let series_id = ensure_series(&tx, series)?;
                    tx.execute(
                        "INSERT INTO books_series_link (book, series) VALUES (?1, ?2)",
                        params![new_id, series_id],
                    )
                    .map_err(|e| CalibreError::Sql(format!("restore series: {e}")))?;
                }
            }
            for language in &payload.languages {
                let language_id = ensure_language(&tx, language)?;
                link_language(&tx, new_id, language_id)?;
            }
            for identifier in &payload.identifiers {
                tx.execute(
                    "INSERT OR REPLACE INTO identifiers (book, type, val) VALUES (?1, ?2, ?3)",
                    params![new_id, identifier.scheme, identifier.value],
                )
                .map_err(|e| CalibreError::Sql(format!("restore identifier: {e}")))?;
            }
            if let Some(comments) = payload.comments.as_deref() {
                set_comment(&tx, new_id, comments)?;
            }
            mark_dirty(&tx, new_id)?;
            tx.execute(
                "DELETE FROM book_trash WHERE trash_id = ?1",
                params![trash_id],
            )
            .map_err(|e| CalibreError::Sql(format!("remove trash {trash_id}: {e}")))?;
            restored.push(new_id);
        }
        tx.commit()
            .map_err(|e| CalibreError::Sql(format!("commit restore: {e}")))?;
        Ok(restored)
    })();

    if result.is_err() {
        for (dest, source) in moved.iter().rev() {
            let _ = std::fs::rename(dest, source);
        }
    }
    result
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeSide {
    pub id: i64,
    pub title: String,
    pub authors: Vec<String>,
    pub formats: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeConflict {
    pub field: String,
    pub keeper: String,
    pub loser: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergePreview {
    pub can_merge: bool,
    pub reason: Option<String>,
    pub keeper: MergeSide,
    pub loser: MergeSide,
    /// Fields where both sides have a value and the values differ. Merge keeps
    /// the keeper's value and unions set-valued fields, so these are shown
    /// before the user commits rather than silently resolved.
    pub conflicts: Vec<MergeConflict>,
}

fn merge_side(conn: &Connection, id: i64) -> Result<MergeSide> {
    let title: String = conn
        .query_row("SELECT title FROM books WHERE id = ?1", params![id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| CalibreError::Sql(format!("book {id}: {e}")))?
        .ok_or_else(|| CalibreError::Invalid(format!("book {id} does not exist")))?;
    let mut stmt = conn
        .prepare(
            "SELECT a.name FROM books_authors_link l JOIN authors a ON a.id = l.author
             WHERE l.book = ?1 ORDER BY l.id",
        )
        .map_err(|e| CalibreError::Sql(format!("authors of {id}: {e}")))?;
    let authors = stmt
        .query_map(params![id], |r| r.get::<_, String>(0))
        .map_err(|e| CalibreError::Sql(format!("authors of {id}: {e}")))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| CalibreError::Sql(format!("authors of {id}: {e}")))?;
    let mut formats = Vec::new();
    let mut stmt = conn
        .prepare("SELECT format FROM data WHERE book = ?1 ORDER BY format")
        .map_err(|e| CalibreError::Sql(format!("formats of {id}: {e}")))?;
    for row in stmt
        .query_map(params![id], |r| r.get::<_, String>(0))
        .map_err(|e| CalibreError::Sql(format!("formats of {id}: {e}")))?
    {
        formats.push(
            row.map_err(|e| CalibreError::Sql(format!("formats of {id}: {e}")))?
                .to_uppercase(),
        );
    }
    let mut stmt = conn
        .prepare("SELECT format FROM book_sources WHERE book = ?1 AND state = 'ok'")
        .map_err(|e| CalibreError::Sql(format!("sources of {id}: {e}")))?;
    for row in stmt
        .query_map(params![id], |r| r.get::<_, String>(0))
        .map_err(|e| CalibreError::Sql(format!("sources of {id}: {e}")))?
    {
        let format = row
            .map_err(|e| CalibreError::Sql(format!("sources of {id}: {e}")))?
            .to_uppercase();
        if !formats.contains(&format) {
            formats.push(format);
        }
    }
    formats.sort();
    Ok(MergeSide {
        id,
        title,
        authors,
        formats,
    })
}

/// Diff two books before merging. No writes.
pub fn merge_preview(conn: &Connection, keeper: i64, loser: i64) -> Result<MergePreview> {
    if keeper == loser {
        return Err(CalibreError::Invalid(
            "a book cannot merge with itself".into(),
        ));
    }
    let keeper_side = merge_side(conn, keeper)?;
    let loser_side = merge_side(conn, loser)?;
    let overlap: Vec<&String> = keeper_side
        .formats
        .iter()
        .filter(|format| loser_side.formats.contains(format))
        .collect();
    let (can_merge, reason) = if let Some(format) = overlap.first() {
        (
            false,
            Some(format!(
                "both books hold {format}; merging would drop one of the two files"
            )),
        )
    } else {
        (true, None)
    };

    let keeper_meta = get_book_metadata(conn, keeper)?
        .ok_or_else(|| CalibreError::Invalid(format!("book {keeper} does not exist")))?;
    let loser_meta = get_book_metadata(conn, loser)?
        .ok_or_else(|| CalibreError::Invalid(format!("book {loser} does not exist")))?;
    let keeper_series = book_series(conn, keeper)?;
    let loser_series = book_series(conn, loser)?;
    let keeper_tags = book_tags(conn, keeper)?;
    let loser_tags = book_tags(conn, loser)?;

    let mut conflicts = Vec::new();
    if keeper_side.title != loser_side.title {
        conflicts.push(MergeConflict {
            field: "title".into(),
            keeper: keeper_side.title.clone(),
            loser: loser_side.title.clone(),
        });
    }
    if !same_set(&keeper_side.authors, &loser_side.authors) {
        conflicts.push(MergeConflict {
            field: "authors".into(),
            keeper: keeper_side.authors.join(", "),
            loser: loser_side.authors.join(", "),
        });
    }
    if !same_set(&keeper_tags, &loser_tags) {
        conflicts.push(MergeConflict {
            field: "tags".into(),
            keeper: keeper_tags.join(", "),
            loser: loser_tags.join(", "),
        });
    }
    if let (Some(a), Some(b)) = (
        keeper_meta.publisher.as_deref(),
        loser_meta.publisher.as_deref(),
    ) {
        if a != b {
            conflicts.push(MergeConflict {
                field: "publisher".into(),
                keeper: a.into(),
                loser: b.into(),
            });
        }
    }
    if let (Some(a), Some(b)) = (keeper_series.as_deref(), loser_series.as_deref()) {
        if a != b {
            conflicts.push(MergeConflict {
                field: "series".into(),
                keeper: a.into(),
                loser: b.into(),
            });
        }
    }
    if let (Some(a), Some(b)) = (
        keeper_meta.comments.as_deref(),
        loser_meta.comments.as_deref(),
    ) {
        if a != b {
            conflicts.push(MergeConflict {
                field: "comments".into(),
                keeper: a.into(),
                loser: b.into(),
            });
        }
    }

    Ok(MergePreview {
        can_merge,
        reason,
        keeper: keeper_side,
        loser: loser_side,
        conflicts,
    })
}

fn same_set(a: &[String], b: &[String]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().all(|value| b.contains(value))
}

fn book_tags(conn: &Connection, id: i64) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare(
            "SELECT t.name FROM books_tags_link l JOIN tags t ON t.id = l.tag
             WHERE l.book = ?1 ORDER BY t.name",
        )
        .map_err(|e| CalibreError::Sql(format!("tags of {id}: {e}")))?;
    let rows = stmt
        .query_map(params![id], |r| r.get(0))
        .map_err(|e| CalibreError::Sql(format!("tags of {id}: {e}")))?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| CalibreError::Sql(format!("tags of {id}: {e}")))
}

fn book_series(conn: &Connection, id: i64) -> Result<Option<String>> {
    conn.query_row(
        "SELECT s.name FROM books_series_link l JOIN series s ON s.id = l.series
         WHERE l.book = ?1",
        params![id],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| CalibreError::Sql(format!("series of {id}: {e}")))
}

/// Merge `loser` into `keeper`, returning warnings for files that could not be
/// moved.
///
/// Formats must be disjoint. Data rows and their files move into the keeper's
/// directory, `book_sources` rows follow, blank metadata is filled, set-valued
/// metadata is unioned and the loser's cover is copied only when the keeper has
/// none. The loser row is deleted last, so Calibre's delete trigger cleans the
/// rest.
pub fn merge_books(
    conn: &Connection,
    library_root: &Path,
    keeper: i64,
    loser: i64,
) -> Result<Vec<String>> {
    if keeper == loser {
        return Err(CalibreError::Invalid(
            "a book cannot merge with itself".into(),
        ));
    }
    let preview = merge_preview(conn, keeper, loser)?;
    if !preview.can_merge {
        return Err(CalibreError::Invalid(
            preview
                .reason
                .unwrap_or_else(|| "books cannot be merged".into()),
        ));
    }

    let keeper_title: String = conn
        .query_row(
            "SELECT title FROM books WHERE id = ?1",
            params![keeper],
            |r| r.get(0),
        )
        .map_err(|e| CalibreError::Sql(format!("keeper title: {e}")))?;
    let keeper_path: String = conn
        .query_row(
            "SELECT path FROM books WHERE id = ?1",
            params![keeper],
            |r| r.get(0),
        )
        .map_err(|e| CalibreError::Sql(format!("keeper path: {e}")))?;
    let loser_path: String = conn
        .query_row(
            "SELECT path FROM books WHERE id = ?1",
            params![loser],
            |r| r.get(0),
        )
        .map_err(|e| CalibreError::Sql(format!("loser path: {e}")))?;
    let keeper_dir = library_root.join(&keeper_path);
    let loser_dir = library_root.join(&loser_path);
    let mut warnings = Vec::new();

    // Files first, then the rows that point at them. A failed rename leaves the
    // transaction uncommitted and the books as they were.
    let data_rows: Vec<(String, String, i64)> = {
        let mut stmt = conn
            .prepare("SELECT format, name, uncompressed_size FROM data WHERE book = ?1")
            .map_err(|e| CalibreError::Sql(format!("data of {loser}: {e}")))?;
        let rows = stmt
            .query_map(params![loser], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| CalibreError::Sql(format!("data of {loser}: {e}")))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| CalibreError::Sql(format!("data of {loser}: {e}")))?
    };

    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(|e| CalibreError::Sql(format!("begin merge: {e}")))?;
    if !keeper_path.is_empty() {
        std::fs::create_dir_all(&keeper_dir)
            .map_err(|e| CalibreError::Io(format!("create {}: {e}", keeper_dir.display())))?;
    }

    for (format, name, size) in &data_rows {
        let source = library_root.join(name);
        if !source.exists() {
            warnings.push(format!("missing {format} file {name}"));
            continue;
        }
        let filename = source
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("{keeper_title}.{}", format.to_lowercase()));
        let dest = keeper_dir.join(&filename);
        if dest.exists() {
            warnings.push(format!("{filename} already exists in the keeper"));
            continue;
        }
        std::fs::rename(&source, &dest)
            .map_err(|e| CalibreError::Io(format!("move {}: {e}", source.display())))?;
        let relative = if keeper_path.is_empty() {
            dest.to_string_lossy().into_owned()
        } else {
            Path::new(&keeper_path)
                .join(&filename)
                .to_string_lossy()
                .into_owned()
        };
        tx.execute(
            "UPDATE data SET book = ?2, name = ?3, uncompressed_size = ?4
             WHERE book = ?1 AND format = ?5",
            params![loser, keeper, relative, size, format],
        )
        .map_err(|e| CalibreError::Sql(format!("move data row {format}: {e}")))?;
    }

    tx.execute(
        "UPDATE book_sources SET book = ?2 WHERE book = ?1",
        params![loser, keeper],
    )
    .map_err(|e| CalibreError::Sql(format!("move sources: {e}")))?;
    // Managed source paths followed their files into the keeper directory.
    for (format, name, _) in &data_rows {
        if let Some(filename) = Path::new(name).file_name() {
            let old = Path::new(&loser_path)
                .join(filename)
                .to_string_lossy()
                .into_owned();
            let new = if keeper_path.is_empty() {
                String::new()
            } else {
                Path::new(&keeper_path)
                    .join(filename)
                    .to_string_lossy()
                    .into_owned()
            };
            let _ = tx.execute(
                "UPDATE book_sources SET path = ?2 WHERE book = ?1 AND format = ?3 AND path = ?4",
                params![keeper, new, format.to_lowercase(), old],
            );
        }
    }

    let keeper_meta = get_book_metadata(&tx, keeper)?
        .ok_or_else(|| CalibreError::Invalid(format!("book {keeper} does not exist")))?;
    let loser_meta = get_book_metadata(&tx, loser)?
        .ok_or_else(|| CalibreError::Invalid(format!("book {loser} does not exist")))?;

    if keeper_meta.publisher.is_none() {
        if let Some(publisher) = loser_meta.publisher.as_deref() {
            let publisher_id = ensure_publisher(&tx, publisher)?;
            link_publisher(&tx, keeper, publisher_id)?;
        }
    }
    if keeper_meta.comments.is_none() {
        if let Some(comments) = loser_meta.comments.as_deref() {
            set_comment(&tx, keeper, comments)?;
        }
    }
    for tag in book_tags(&tx, loser)? {
        if !book_tags(&tx, keeper)?.contains(&tag) {
            let tag_id = ensure_tag(&tx, &tag)?;
            link_tag(&tx, keeper, tag_id)?;
        }
    }
    for author in preview.loser.authors.clone() {
        if !preview.keeper.authors.contains(&author) {
            let author_id = ensure_author(&tx, &author)?;
            link_author(&tx, keeper, author_id)?;
        }
    }
    for language in loser_meta.languages {
        if !keeper_meta.languages.contains(&language) {
            let language_id = ensure_language(&tx, &language)?;
            link_language(&tx, keeper, language_id)?;
        }
    }
    for identifier in loser_meta.identifiers {
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM identifiers WHERE book = ?1 AND type = ?2)",
                params![keeper, identifier.scheme],
                |r| r.get(0),
            )
            .map_err(|e| CalibreError::Sql(format!("identifier check: {e}")))?;
        if !exists {
            tx.execute(
                "INSERT INTO identifiers (book, type, val) VALUES (?1, ?2, ?3)",
                params![keeper, identifier.scheme, identifier.value],
            )
            .map_err(|e| CalibreError::Sql(format!("copy identifier: {e}")))?;
        }
    }
    if book_series(&tx, keeper)?.is_none() {
        if let Some(series) = book_series(&tx, loser)? {
            let series_id = ensure_series(&tx, &series)?;
            tx.execute(
                "INSERT INTO books_series_link (book, series) VALUES (?1, ?2)",
                params![keeper, series_id],
            )
            .map_err(|e| CalibreError::Sql(format!("copy series: {e}")))?;
            let index: f64 = tx
                .query_row(
                    "SELECT series_index FROM books WHERE id = ?1",
                    params![loser],
                    |r| r.get(0),
                )
                .map_err(|e| CalibreError::Sql(format!("series index: {e}")))?;
            tx.execute(
                "UPDATE books SET series_index = ?2 WHERE id = ?1",
                params![keeper, index],
            )
            .map_err(|e| CalibreError::Sql(format!("copy series index: {e}")))?;
        }
    }
    let keeper_cover: bool = tx
        .query_row(
            "SELECT has_cover FROM books WHERE id = ?1",
            params![keeper],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| CalibreError::Sql(format!("keeper cover: {e}")))?
        != 0;
    let loser_cover: bool = tx
        .query_row(
            "SELECT has_cover FROM books WHERE id = ?1",
            params![loser],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| CalibreError::Sql(format!("loser cover: {e}")))?
        != 0;
    if !keeper_cover && loser_cover && !keeper_path.is_empty() {
        for extension in ["jpg", "png", "gif", "webp"] {
            let source = loser_dir.join(format!("cover.{extension}"));
            if source.exists() {
                let dest = keeper_dir.join(format!("cover.{extension}"));
                if let Err(e) = std::fs::copy(&source, &dest) {
                    warnings.push(format!("copy cover: {e}"));
                } else {
                    tx.execute(
                        "UPDATE books SET has_cover = 1 WHERE id = ?1",
                        params![keeper],
                    )
                    .map_err(|e| CalibreError::Sql(format!("set cover flag: {e}")))?;
                }
                break;
            }
        }
    }

    let _ = fts::remove(&tx, loser);
    tx.execute("DELETE FROM books WHERE id = ?1", params![loser])
        .map_err(|e| CalibreError::Sql(format!("delete loser: {e}")))?;
    tx.execute(
        "UPDATE books SET last_modified = strftime('%Y-%m-%d %H:%M:%f','now') WHERE id = ?1",
        params![keeper],
    )
    .map_err(|e| CalibreError::Sql(format!("touch keeper: {e}")))?;
    mark_dirty(&tx, keeper)?;
    tx.commit()
        .map_err(|e| CalibreError::Sql(format!("commit merge: {e}")))?;
    let _ = fts::index_book(conn, keeper);
    if !loser_dir.as_os_str().is_empty() && loser_dir.exists() {
        let _ = std::fs::remove_dir(&loser_dir);
    }
    Ok(warnings)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomColumn {
    pub id: i64,
    pub label: String,
    pub name: String,
    pub datatype: String,
    pub is_multiple: bool,
    pub editable: bool,
    pub normalized: bool,
    /// Enumeration columns only: the allowed values from `display`.
    pub enum_values: Vec<String>,
    /// Composite columns only: the template from `display.composite_template`.
    pub template: Option<String>,
    /// Datetime columns only: `display.date_format`.
    pub date_format: Option<String>,
    /// Int and float columns only: `display.number_format`.
    pub number_format: Option<String>,
    /// UI position from the additive `column_layout` table.
    pub position: i64,
    /// Whether the column manager currently hides this column.
    pub hidden: bool,
}

fn custom_table_names(id: i64) -> (String, String) {
    (
        format!("custom_column_{id}"),
        format!("books_custom_column_{id}_link"),
    )
}

fn validate_column_label(label: &str) -> Result<()> {
    if label.is_empty() {
        return Err(CalibreError::Invalid("column label is empty".into()));
    }
    let mut chars = label.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_lowercase()) {
        return Err(CalibreError::Invalid(
            "column label must start with a lower-case letter".into(),
        ));
    }
    if !label
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(CalibreError::Invalid(
            "column label may contain only lower-case letters, digits and underscores".into(),
        ));
    }
    Ok(())
}

fn custom_sql_type(datatype: &str) -> Result<&'static str> {
    match datatype {
        "rating" | "int" | "bool" => Ok("INT"),
        "text" | "comments" | "series" | "enumeration" => Ok("TEXT"),
        "float" => Ok("REAL"),
        "datetime" => Ok("timestamp"),
        "composite" => Err(CalibreError::Invalid(
            "composite columns depend on the template language and land in R2".into(),
        )),
        other => Err(CalibreError::Invalid(format!(
            "{other:?} is not a Calibre column datatype"
        ))),
    }
}

/// List visible custom columns in `custom_columns` order.
pub fn list_custom_columns(conn: &Connection) -> Result<Vec<CustomColumn>> {
    let mut stmt = conn
        .prepare(
            "SELECT c.id, c.label, c.name, c.datatype, c.is_multiple, c.editable,
                    c.normalized, c.display, coalesce(l.position, c.id), coalesce(l.hidden, 0)
             FROM custom_columns c
             LEFT JOIN column_layout l ON l.label = c.label
             WHERE c.mark_for_delete = 0
             ORDER BY coalesce(l.position, c.id), c.id",
        )
        .map_err(|e| CalibreError::Sql(format!("list custom columns: {e}")))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)? != 0,
                r.get::<_, i64>(5)? != 0,
                r.get::<_, i64>(6)? != 0,
                r.get::<_, String>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)? != 0,
            ))
        })
        .map_err(|e| CalibreError::Sql(format!("list custom columns: {e}")))?;
    let mut out = Vec::new();
    for row in rows {
        let (
            id,
            label,
            name,
            datatype,
            is_multiple,
            editable,
            normalized,
            display,
            position,
            hidden,
        ) = row.map_err(|e| CalibreError::Sql(format!("custom column row: {e}")))?;
        let display_json = serde_json::from_str::<serde_json::Value>(&display).unwrap_or_default();
        let template = display_json
            .get("composite_template")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        let date_format = display_json
            .get("date_format")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        let number_format = display_json
            .get("number_format")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        let enum_values = serde_json::from_str::<serde_json::Value>(&display)
            .ok()
            .and_then(|value| value.get("enum_values").cloned())
            .and_then(|value| value.as_array().cloned())
            .map(|values| {
                values
                    .into_iter()
                    .filter_map(|value| value.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        out.push(CustomColumn {
            id,
            label,
            name,
            datatype,
            is_multiple,
            editable,
            normalized,
            enum_values,
            template,
            date_format,
            number_format,
            position,
            hidden,
        });
    }
    Ok(out)
}

/// Create a Calibre custom column exactly the way Calibre does: the
/// `custom_columns` row, then either a value table plus a link table
/// (normalised types: text, series, enumeration) or a single book-value table
/// (scalar types). Composite columns are refused until the template language
/// exists.
pub fn create_custom_column(
    conn: &Connection,
    label: &str,
    name: &str,
    datatype: &str,
    is_multiple: bool,
    enum_values: &[String],
) -> Result<i64> {
    validate_column_label(label)?;
    if name.trim().is_empty() {
        return Err(CalibreError::Invalid("column name is empty".into()));
    }
    let datatype = datatype.trim().to_lowercase();
    let sql_type = custom_sql_type(&datatype)?;
    let is_multiple = is_multiple && datatype == "text";
    let normalized = !matches!(
        datatype.as_str(),
        "datetime" | "comments" | "int" | "bool" | "float" | "rating"
    );
    let display = if datatype == "enumeration" {
        serde_json::json!({ "enum_values": enum_values })
    } else {
        serde_json::json!({})
    };

    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(|e| CalibreError::Sql(format!("begin column create: {e}")))?;
    tx.execute(
        "INSERT INTO custom_columns
            (label, name, datatype, is_multiple, editable, display, normalized)
         VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)",
        params![
            label,
            name.trim(),
            datatype,
            i64::from(is_multiple),
            display.to_string(),
            i64::from(normalized)
        ],
    )
    .map_err(|e| CalibreError::Sql(format!("insert custom column: {e}")))?;
    let id = tx.last_insert_rowid();
    let (table, link_table) = custom_table_names(id);

    let mut script = String::new();
    if normalized {
        let extra = if datatype == "series" {
            "extra REAL,"
        } else {
            ""
        };
        script.push_str(&format!(
            "CREATE TABLE {table} (
                id    INTEGER PRIMARY KEY AUTOINCREMENT,
                value {sql_type} NOT NULL COLLATE NOCASE,
                link  TEXT NOT NULL DEFAULT '',
                UNIQUE(value));
             CREATE INDEX {table}_idx ON {table} (value COLLATE NOCASE);
             CREATE TABLE {link_table} (
                id    INTEGER PRIMARY KEY AUTOINCREMENT,
                book  INTEGER NOT NULL,
                value INTEGER NOT NULL,
                {extra}
                UNIQUE(book, value));
             CREATE INDEX {link_table}_aidx ON {link_table} (value);
             CREATE INDEX {link_table}_bidx ON {link_table} (book);
             CREATE TRIGGER fkc_insert_{link_table}
                BEFORE INSERT ON {link_table}
                BEGIN
                    SELECT CASE
                        WHEN (SELECT id FROM books WHERE id = NEW.book) IS NULL
                        THEN RAISE(ABORT, 'Foreign key violation: book not in books')
                        WHEN (SELECT id FROM {table} WHERE id = NEW.value) IS NULL
                        THEN RAISE(ABORT, 'Foreign key violation: value not in {table}')
                    END;
                END;
             CREATE TRIGGER fkc_update_book_{link_table}
                BEFORE UPDATE OF book ON {link_table}
                BEGIN
                    SELECT CASE
                        WHEN (SELECT id FROM books WHERE id = NEW.book) IS NULL
                        THEN RAISE(ABORT, 'Foreign key violation: book not in books')
                    END;
                END;
             CREATE TRIGGER fkc_update_value_{link_table}
                BEFORE UPDATE OF value ON {link_table}
                BEGIN
                    SELECT CASE
                        WHEN (SELECT id FROM {table} WHERE id = NEW.value) IS NULL
                        THEN RAISE(ABORT, 'Foreign key violation: value not in {table}')
                    END;
                END;
             CREATE TRIGGER fkc_delete_{link_table}
                AFTER DELETE ON {table}
                BEGIN
                    DELETE FROM {link_table} WHERE value = OLD.id;
                END;
             CREATE VIEW tag_browser_{table} AS SELECT
                id, value,
                (SELECT COUNT(id) FROM {link_table} WHERE value = {table}.id) count,
                0.0 avg_rating,
                value AS sort
             FROM {table};
             CREATE VIEW tag_browser_filtered_{table} AS SELECT
                id, value,
                (SELECT COUNT({link_table}.id) FROM {link_table}
                 WHERE value = {table}.id AND books_list_filter(book)) count,
                0.0 avg_rating,
                value AS sort
             FROM {table};"
        ));
    } else {
        script.push_str(&format!(
            "CREATE TABLE {table} (
                id    INTEGER PRIMARY KEY AUTOINCREMENT,
                book  INTEGER,
                value {sql_type} NOT NULL,
                UNIQUE(book));
             CREATE INDEX {table}_idx ON {table} (book);
             CREATE TRIGGER fkc_insert_{table}
                BEFORE INSERT ON {table}
                BEGIN
                    SELECT CASE
                        WHEN (SELECT id FROM books WHERE id = NEW.book) IS NULL
                        THEN RAISE(ABORT, 'Foreign key violation: book not in books')
                    END;
                END;
             CREATE TRIGGER fkc_update_{table}
                BEFORE UPDATE OF book ON {table}
                BEGIN
                    SELECT CASE
                        WHEN (SELECT id FROM books WHERE id = NEW.book) IS NULL
                        THEN RAISE(ABORT, 'Foreign key violation: book not in books')
                    END;
                END;"
        ));
    }
    tx.execute_batch(&script)
        .map_err(|e| CalibreError::Sql(format!("create column tables: {e}")))?;
    tx.commit()
        .map_err(|e| CalibreError::Sql(format!("commit column create: {e}")))?;
    Ok(id)
}

/// Create a Calibre composite column. Composite columns have no value table:
/// the value is computed from `display.composite_template` on read, which is
/// why the template is validated before the row is inserted.
pub fn create_composite_column(
    conn: &Connection,
    label: &str,
    name: &str,
    template: &str,
) -> Result<i64> {
    validate_column_label(label)?;
    if name.trim().is_empty() {
        return Err(CalibreError::Invalid("column name is empty".into()));
    }
    lorebook_template::Template::parse_program(template)
        .map_err(|e| CalibreError::Invalid(format!("composite template: {e}")))?;
    let display = serde_json::json!({ "composite_template": template });
    conn.execute(
        "INSERT INTO custom_columns
            (label, name, datatype, is_multiple, editable, display, normalized)
         VALUES (?1, ?2, 'composite', 0, 1, ?3, 0)",
        params![label, name.trim(), display.to_string()],
    )
    .map_err(|e| CalibreError::Sql(format!("insert composite column: {e}")))?;
    Ok(conn.last_insert_rowid())
}

/// Retune an existing composite column. The template is validated before the
/// row is touched, so a bad edit cannot leave a column that fails on every
/// read. Other `display` keys (if any) are preserved.
pub fn set_composite_template(conn: &Connection, label: &str, template: &str) -> Result<bool> {
    let column = column_by_label(conn, label)?;
    if column.datatype != "composite" {
        return Err(CalibreError::Invalid(format!(
            "column {label:?} is {}, not composite",
            column.datatype
        )));
    }
    lorebook_template::Template::parse_program(template)
        .map_err(|e| CalibreError::Invalid(format!("composite template: {e}")))?;
    let display: String = conn
        .query_row(
            "SELECT display FROM custom_columns WHERE label = ?1",
            params![label],
            |r| r.get(0),
        )
        .map_err(|e| CalibreError::Sql(format!("read column display: {e}")))?;
    let mut value = serde_json::from_str::<serde_json::Value>(&display)
        .unwrap_or_else(|_| serde_json::json!({}));
    if let Some(object) = value.as_object_mut() {
        object.insert("composite_template".into(), serde_json::json!(template));
    } else {
        value = serde_json::json!({ "composite_template": template });
    }
    let changed = conn
        .execute(
            "UPDATE custom_columns SET display = ?1 WHERE label = ?2",
            params![value.to_string(), label],
        )
        .map_err(|e| CalibreError::Sql(format!("update composite template: {e}")))?;
    Ok(changed > 0)
}

/// Store Calibre's per-column display format. `date_format` applies to
/// datetime columns, `number_format` to int/float columns; an empty string
/// removes the key. Other `display` keys are preserved, and the format is
/// validated before the row is touched.
pub fn set_column_format(
    conn: &Connection,
    label: &str,
    date_format: Option<&str>,
    number_format: Option<&str>,
) -> Result<bool> {
    if date_format.is_none() && number_format.is_none() {
        return Err(CalibreError::Invalid(
            "give a date format or a number format".into(),
        ));
    }
    let column = column_by_label(conn, label)?;
    let display: String = conn
        .query_row(
            "SELECT display FROM custom_columns WHERE label = ?1",
            params![label],
            |r| r.get(0),
        )
        .map_err(|e| CalibreError::Sql(format!("read column display: {e}")))?;
    let mut value = serde_json::from_str::<serde_json::Value>(&display)
        .unwrap_or_else(|_| serde_json::json!({}));
    if !value.is_object() {
        value = serde_json::json!({});
    }
    let object = value.as_object_mut().expect("object was ensured");

    if let Some(format) = date_format {
        if column.datatype != "datetime" {
            return Err(CalibreError::Invalid(format!(
                "column {label:?} is {}, not datetime",
                column.datatype
            )));
        }
        let format = format.trim();
        if format.is_empty() {
            object.remove("date_format");
        } else {
            validate_date_format(format)?;
            object.insert("date_format".into(), serde_json::json!(format));
        }
    }
    if let Some(format) = number_format {
        if !matches!(column.datatype.as_str(), "int" | "float") {
            return Err(CalibreError::Invalid(format!(
                "column {label:?} is {}, not int or float",
                column.datatype
            )));
        }
        let format = format.trim();
        if format.is_empty() {
            object.remove("number_format");
        } else {
            validate_number_format(format)?;
            object.insert("number_format".into(), serde_json::json!(format));
        }
    }
    let changed = conn
        .execute(
            "UPDATE custom_columns SET display = ?1 WHERE label = ?2",
            params![value.to_string(), label],
        )
        .map_err(|e| CalibreError::Sql(format!("update column format: {e}")))?;
    Ok(changed > 0)
}

/// Accept the tokens Calibre writes and the separators a date format uses.
fn validate_date_format(format: &str) -> Result<()> {
    let mut rest = format;
    let mut saw_token = false;
    while !rest.is_empty() {
        let mut matched = false;
        for token in ["yyyy", "MMMM", "MMM", "yy", "MM", "dd"] {
            if let Some(after) = rest.strip_prefix(token) {
                rest = after;
                matched = true;
                saw_token = true;
                break;
            }
        }
        if matched {
            continue;
        }
        let Some(ch) = rest.chars().next() else { break };
        if "/-.,: ".contains(ch) {
            rest = &rest[ch.len_utf8()..];
        } else {
            return Err(CalibreError::Invalid(format!(
                "date format {format:?} has unsupported token {ch:?}"
            )));
        }
    }
    if saw_token {
        Ok(())
    } else {
        Err(CalibreError::Invalid(format!(
            "date format {format:?} has no date tokens"
        )))
    }
}

/// Calibre stores a Python format string such as `${0:04d}`. This checks the
/// shape Lorebook can render; other Python format forms are refused rather
/// than stored and ignored.
fn validate_number_format(format: &str) -> Result<()> {
    let core = format.strip_prefix('$').unwrap_or(format);
    let Some(body) = core.strip_prefix("{0:") else {
        return Err(CalibreError::Invalid(format!(
            "number format {format:?} must look like {{0:04d}}"
        )));
    };
    let Some(body) = body.strip_suffix('}') else {
        return Err(CalibreError::Invalid(format!(
            "number format {format:?} must close with }}"
        )));
    };
    if !body.is_empty() && (body.ends_with('d') || body.ends_with('f')) {
        Ok(())
    } else {
        Err(CalibreError::Invalid(format!(
            "number format {format:?} must end in d or f"
        )))
    }
}

/// Build the context a composite template sees for one book. Values are
/// strings because that is what a template renders; `series_index` keeps its
/// numeric form for numeric format specs.
fn template_context(
    conn: &Connection,
    book: i64,
) -> Result<std::collections::HashMap<String, String>> {
    let row = conn
        .query_row(
            "SELECT title, coalesce(authors,''), coalesce(series,''),
                    series_index, coalesce(tags,''), coalesce(publisher,''),
                    coalesce(comments,''), coalesce(formats,''), coalesce(pubdate,''),
                    coalesce(timestamp,''), id
             FROM meta WHERE id = ?1",
            params![book],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, i64>(10)?,
                ))
            },
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("template context for {book}: {e}")))?;
    let mut context = std::collections::HashMap::new();
    if let Some((
        title,
        authors,
        series,
        series_index,
        tags,
        publisher,
        comments,
        formats,
        pubdate,
        timestamp,
        id,
    )) = row
    {
        context.insert("title".into(), title);
        context.insert("authors".into(), authors);
        context.insert("series".into(), series);
        context.insert("series_index".into(), series_index.to_string());
        context.insert("tags".into(), tags);
        context.insert("publisher".into(), publisher);
        context.insert("comments".into(), comments);
        context.insert("formats".into(), formats);
        context.insert("pubdate".into(), pubdate);
        context.insert("timestamp".into(), timestamp);
        context.insert("id".into(), id.to_string());
    }
    // Composite templates may reference scalar custom columns (Calibre's
    // `#length` reads `$#word_count`). Normalised multi-value columns are
    // skipped; their joined form is not a number.
    for column in list_custom_columns(conn)? {
        if column.datatype == "composite" || column.normalized {
            continue;
        }
        let (table, _) = custom_table_names(column.id);
        let sql = format!("SELECT value FROM {table} WHERE book = ?1");
        let value: Option<rusqlite::types::Value> = conn
            .query_row(&sql, params![book], |r| r.get(0))
            .optional()
            .map_err(|e| CalibreError::Sql(format!("read {table}: {e}")))?;
        let Some(value) = value else { continue };
        let text = match value {
            rusqlite::types::Value::Text(text) => text,
            rusqlite::types::Value::Integer(value) => value.to_string(),
            rusqlite::types::Value::Real(value) => value.to_string(),
            _ => continue,
        };
        context.insert(column.label, text);
    }
    Ok(context)
}

/// One entry in the column manager's layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnLayout {
    pub label: String,
    pub position: i64,
    pub hidden: bool,
}

/// Persist ordering and visibility for the given columns. Labels that do not
/// exist are refused before any row is written.
pub fn arrange_columns(conn: &Connection, entries: &[ColumnLayout]) -> Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(|e| CalibreError::Sql(format!("begin column arrange: {e}")))?;
    for entry in entries {
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM custom_columns WHERE label = ?1 AND mark_for_delete = 0)",
                params![entry.label],
                |r| r.get(0),
            )
            .map_err(|e| CalibreError::Sql(format!("check column {}: {e}", entry.label)))?;
        if !exists {
            return Err(CalibreError::Invalid(format!(
                "column {:?} does not exist",
                entry.label
            )));
        }
        tx.execute(
            "INSERT INTO column_layout (label, position, hidden) VALUES (?1, ?2, ?3)
             ON CONFLICT(label) DO UPDATE SET position = excluded.position,
                                              hidden = excluded.hidden,
                                              updated_at = CURRENT_TIMESTAMP",
            params![entry.label, entry.position, i64::from(entry.hidden)],
        )
        .map_err(|e| CalibreError::Sql(format!("arrange {}: {e}", entry.label)))?;
    }
    tx.commit()
        .map_err(|e| CalibreError::Sql(format!("commit column arrange: {e}")))?;
    Ok(())
}

/// Rename a custom column's display name. The label — Calibre's stable key —
/// does not change, so values, templates and saved searches keep working.
pub fn rename_custom_column(conn: &Connection, label: &str, name: &str) -> Result<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CalibreError::Invalid("column name is empty".into()));
    }
    let changed = conn
        .execute(
            "UPDATE custom_columns SET name = ?2 WHERE label = ?1 AND mark_for_delete = 0",
            params![label, name],
        )
        .map_err(|e| CalibreError::Sql(format!("rename column {label}: {e}")))?;
    if changed == 0 {
        return Err(CalibreError::Invalid(format!(
            "column {label:?} does not exist"
        )));
    }
    Ok(())
}

/// A saved command chain, as the manager lists it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedChain {
    pub name: String,
    pub steps: String,
    pub created_at: String,
}

pub fn save_chain(conn: &Connection, name: &str, steps: &str) -> Result<()> {
    serde_json::from_str::<serde_json::Value>(steps)
        .map_err(|e| CalibreError::Invalid(format!("chain steps are not JSON: {e}")))?;
    conn.execute(
        "INSERT INTO command_chains (name, steps) VALUES (?1, ?2)
         ON CONFLICT(name) DO UPDATE SET steps = excluded.steps",
        params![name, steps],
    )
    .map_err(|e| CalibreError::Sql(format!("save chain: {e}")))?;
    Ok(())
}

pub fn list_chains(conn: &Connection) -> Result<Vec<SavedChain>> {
    let mut stmt = conn
        .prepare("SELECT name, steps, created_at FROM command_chains ORDER BY name COLLATE NOCASE")
        .map_err(|e| CalibreError::Sql(format!("prepare chains: {e}")))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SavedChain {
                name: r.get(0)?,
                steps: r.get(1)?,
                created_at: r.get(2)?,
            })
        })
        .map_err(|e| CalibreError::Sql(format!("query chains: {e}")))?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| CalibreError::Sql(format!("read chain: {e}")))
}

pub fn get_chain(conn: &Connection, name: &str) -> Result<Option<String>> {
    let mut stmt = conn
        .prepare("SELECT steps FROM command_chains WHERE name = ?1")
        .map_err(|e| CalibreError::Sql(format!("prepare chain: {e}")))?;
    let mut rows = stmt
        .query_map(params![name], |r| r.get(0))
        .map_err(|e| CalibreError::Sql(format!("query chain: {e}")))?;
    match rows.next() {
        Some(row) => {
            Ok(Some(row.map_err(|e| {
                CalibreError::Sql(format!("read chain: {e}"))
            })?))
        }
        None => Ok(None),
    }
}

pub fn delete_chain(conn: &Connection, name: &str) -> Result<bool> {
    let changed = conn
        .execute("DELETE FROM command_chains WHERE name = ?1", params![name])
        .map_err(|e| CalibreError::Sql(format!("delete chain: {e}")))?;
    Ok(changed > 0)
}

/// One reading position, keyed by book+format+device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadingState {
    pub book: i64,
    pub format: String,
    pub device: String,
    /// EPUB CFI or another format-specific locator; empty means "start".
    pub cfi: String,
    pub pos_frac: f64,
    pub epoch: String,
}

/// The EPUB canonical fragment identifier for the start of the 0-based
/// `chapter` in spine order. This is the locator a reader can resume from even
/// when the file has been reflowed; the fraction stays the coarse fallback.
pub fn chapter_cfi(chapter: usize) -> String {
    // /6 selects the spine; each itemref is an element step of 2, and !/4
    // enters the content document's body.
    format!("epubcfi(/6/{}!/4)", 2 * (chapter + 1))
}

/// Read a book's position for one format and device.
pub fn get_reading_state(
    conn: &Connection,
    book: i64,
    format: &str,
    device: &str,
) -> Result<Option<ReadingState>> {
    let mut stmt = conn
        .prepare(
            "SELECT book, format, device, cfi, pos_frac, epoch
             FROM reading_state WHERE book = ?1 AND format = ?2 AND device = ?3",
        )
        .map_err(|e| CalibreError::Sql(format!("prepare reading_state: {e}")))?;
    let mut rows = stmt
        .query_map(params![book, format, device], |r| {
            Ok(ReadingState {
                book: r.get(0)?,
                format: r.get(1)?,
                device: r.get(2)?,
                cfi: r.get(3)?,
                pos_frac: r.get(4)?,
                epoch: r.get(5)?,
            })
        })
        .map_err(|e| CalibreError::Sql(format!("query reading_state: {e}")))?;
    match rows.next() {
        Some(row) => {
            Ok(Some(row.map_err(|e| {
                CalibreError::Sql(format!("read reading_state: {e}"))
            })?))
        }
        None => Ok(None),
    }
}

/// The latest position per book for one device. Ordered by `epoch` so an
/// older format does not shadow a newer one; the caller gets at most one row
/// per requested book.
pub fn list_reading_states(
    conn: &Connection,
    book_ids: &[i64],
    device: &str,
) -> Result<Vec<ReadingState>> {
    if device.trim().is_empty() {
        return Err(CalibreError::Invalid("device is empty".into()));
    }
    if book_ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = std::iter::repeat_n("?", book_ids.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT book, format, device, cfi, pos_frac, epoch
         FROM reading_state WHERE device = ? AND book IN ({placeholders})
         ORDER BY book, epoch DESC"
    );
    let mut params: Vec<rusqlite::types::Value> = vec![device.to_string().into()];
    params.extend(book_ids.iter().map(|id| (*id).into()));
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| CalibreError::Sql(format!("prepare reading_state list: {e}")))?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params), |r| {
            Ok(ReadingState {
                book: r.get(0)?,
                format: r.get(1)?,
                device: r.get(2)?,
                cfi: r.get(3)?,
                pos_frac: r.get(4)?,
                epoch: r.get(5)?,
            })
        })
        .map_err(|e| CalibreError::Sql(format!("query reading_state list: {e}")))?;
    let mut seen = std::collections::BTreeSet::new();
    let mut states = Vec::new();
    for row in rows {
        let state = row.map_err(|e| CalibreError::Sql(format!("read reading_state list: {e}")))?;
        if seen.insert(state.book) {
            states.push(state);
        }
    }
    Ok(states)
}

/// Record a reading position. The database's CHECK is the second line of
/// defence; this validates first so callers get a message, not a constraint.
pub fn set_reading_state(
    conn: &Connection,
    book: i64,
    format: &str,
    device: &str,
    cfi: &str,
    pos_frac: f64,
) -> Result<ReadingState> {
    if device.trim().is_empty() {
        return Err(CalibreError::Invalid("device is empty".into()));
    }
    if !pos_frac.is_finite() || !(0.0..=1.0).contains(&pos_frac) {
        return Err(CalibreError::Invalid(format!(
            "pos_frac must be between 0 and 1, got {pos_frac}"
        )));
    }
    let format = format.trim();
    if format.is_empty() {
        return Err(CalibreError::Invalid("format is empty".into()));
    }
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM books WHERE id = ?1)",
            params![book],
            |r| r.get(0),
        )
        .map_err(|e| CalibreError::Sql(format!("book {book}: {e}")))?;
    if !exists {
        return Err(CalibreError::Invalid(format!("book {book} does not exist")));
    }
    conn.execute(
        "INSERT INTO reading_state (book, format, device, cfi, pos_frac, epoch)
         VALUES (?1, ?2, ?3, ?4, ?5, CURRENT_TIMESTAMP)
         ON CONFLICT(book, format, device) DO UPDATE SET
             cfi = excluded.cfi,
             pos_frac = excluded.pos_frac,
             epoch = CURRENT_TIMESTAMP",
        params![book, format, device, cfi, pos_frac],
    )
    .map_err(|e| CalibreError::Sql(format!("write reading_state: {e}")))?;
    get_reading_state(conn, book, format, device)?
        .ok_or_else(|| CalibreError::Sql("reading_state disappeared after write".into()))
}

/// Calibre removes custom-column tables on the next metadata-db upgrade; doing
/// it here would leave rows and views behind if the app stopped halfway.
pub fn delete_custom_column(conn: &Connection, label: &str) -> Result<bool> {
    let changed = conn
        .execute(
            "UPDATE custom_columns SET mark_for_delete = 1 WHERE label = ?1",
            params![label],
        )
        .map_err(|e| CalibreError::Sql(format!("delete custom column: {e}")))?;
    Ok(changed > 0)
}

fn column_by_label(conn: &Connection, label: &str) -> Result<CustomColumn> {
    list_custom_columns(conn)?
        .into_iter()
        .find(|column| column.label == label)
        .ok_or_else(|| CalibreError::Invalid(format!("column {label:?} does not exist")))
}

/// Read every custom-column value for one book, keyed by label.
pub fn custom_values(
    conn: &Connection,
    book: i64,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    use serde_json::Value;
    let mut out = serde_json::Map::new();
    for column in list_custom_columns(conn)? {
        if column.datatype == "composite" {
            if let Some(template) = column.template.as_deref() {
                if let Ok(template) = lorebook_template::Template::parse_program(template) {
                    let context = template_context(conn, book)?;
                    out.insert(
                        column.label.clone(),
                        Value::String(template.render(&context)),
                    );
                }
            }
            continue;
        }
        let (table, link_table) = custom_table_names(column.id);
        if column.normalized {
            let extra = if column.datatype == "series" {
                "l.extra"
            } else {
                "NULL"
            };
            let sql = format!(
                "SELECT v.value, v.link, {extra} FROM {link_table} l
                 JOIN {table} v ON v.id = l.value
                 WHERE l.book = ?1 ORDER BY l.id"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| CalibreError::Sql(format!("read {table}: {e}")))?;
            let rows = stmt
                .query_map(params![book], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<f64>>(2)?,
                    ))
                })
                .map_err(|e| CalibreError::Sql(format!("read {table}: {e}")))?;
            let mut values = Vec::new();
            for row in rows {
                values.push(row.map_err(|e| CalibreError::Sql(format!("read {table}: {e}")))?);
            }
            if values.is_empty() {
                continue;
            }
            if column.datatype == "series" {
                let (name, link, extra) = values.remove(0);
                out.insert(
                    column.label.clone(),
                    serde_json::json!({
                        "name": name,
                        "index": extra.unwrap_or(1.0),
                        "link": link,
                    }),
                );
            } else if column.is_multiple {
                out.insert(
                    column.label.clone(),
                    Value::Array(
                        values
                            .into_iter()
                            .map(|(value, _, _)| Value::String(value))
                            .collect(),
                    ),
                );
            } else {
                out.insert(column.label.clone(), Value::String(values.remove(0).0));
            }
        } else {
            let sql = format!("SELECT value FROM {table} WHERE book = ?1");
            let value: Option<rusqlite::types::Value> = conn
                .query_row(&sql, params![book], |r| r.get(0))
                .optional()
                .map_err(|e| CalibreError::Sql(format!("read {table}: {e}")))?;
            let Some(value) = value else { continue };
            use rusqlite::types::Value as SqlValue;
            let json = match (column.datatype.as_str(), value) {
                ("bool", SqlValue::Integer(i)) => Value::Bool(i != 0),
                ("int" | "rating", SqlValue::Integer(i)) => Value::from(i),
                ("float", SqlValue::Real(f)) => Value::from(f),
                ("float", SqlValue::Integer(i)) => Value::from(i as f64),
                (_, SqlValue::Text(t)) => Value::String(t),
                (_, SqlValue::Integer(i)) => Value::from(i),
                (_, SqlValue::Real(f)) => Value::from(f),
                _ => continue,
            };
            out.insert(column.label.clone(), json);
        }
    }
    Ok(out)
}

/// Set one custom-column value for one book. `Value::Null`, an empty string or
/// an empty array clears the field. Types are validated against the column's
/// declared datatype before any write.
pub fn set_custom_value(
    conn: &Connection,
    book: i64,
    label: &str,
    value: &serde_json::Value,
) -> Result<()> {
    use serde_json::Value;
    let column = column_by_label(conn, label)?;
    if !column.editable {
        return Err(CalibreError::Invalid(format!(
            "column {label:?} is not editable"
        )));
    }
    let (table, link_table) = custom_table_names(column.id);
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(|e| CalibreError::Sql(format!("begin custom value: {e}")))?;
    let exists: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM books WHERE id = ?1)",
            params![book],
            |r| r.get(0),
        )
        .map_err(|e| CalibreError::Sql(format!("book {book}: {e}")))?;
    if !exists {
        return Err(CalibreError::Invalid(format!("book {book} does not exist")));
    }

    if column.normalized {
        tx.execute(
            &format!("DELETE FROM {link_table} WHERE book = ?1"),
            params![book],
        )
        .map_err(|e| CalibreError::Sql(format!("clear {label}: {e}")))?;
        let clear = value.is_null()
            || value.as_str().is_some_and(|s| s.trim().is_empty())
            || value.as_array().is_some_and(Vec::is_empty);
        if !clear {
            if column.datatype == "rating" {
                let rating = value
                    .as_i64()
                    .filter(|n| (0..=10).contains(n))
                    .ok_or_else(|| {
                        CalibreError::Invalid("rating must be between 0 and 10".into())
                    })?;
                tx.execute(
                    &format!("INSERT OR IGNORE INTO {table} (value, link) VALUES (?1, '')"),
                    params![rating],
                )
                .map_err(|e| CalibreError::Sql(format!("ensure {label}: {e}")))?;
                let value_id: i64 = tx
                    .query_row(
                        &format!("SELECT id FROM {table} WHERE value = ?1"),
                        params![rating],
                        |r| r.get(0),
                    )
                    .map_err(|e| CalibreError::Sql(format!("find {label}: {e}")))?;
                tx.execute(
                    &format!("INSERT INTO {link_table} (book, value) VALUES (?1, ?2)"),
                    params![book, value_id],
                )
                .map_err(|e| CalibreError::Sql(format!("link {label}: {e}")))?;
            } else if column.datatype == "series" {
                let (name, index) = match value {
                    Value::String(name) => (name.as_str(), 1.0),
                    Value::Object(map) => {
                        let name = map.get("name").and_then(Value::as_str).ok_or_else(|| {
                            CalibreError::Invalid("series value needs a name".into())
                        })?;
                        let index = map.get("index").and_then(Value::as_f64).unwrap_or(1.0);
                        (name, index)
                    }
                    _ => {
                        return Err(CalibreError::Invalid(
                            "series value must be a name or {name, index}".into(),
                        ))
                    }
                };
                if !index.is_finite() || index < 0.0 {
                    return Err(CalibreError::Invalid(
                        "series index must be a non-negative number".into(),
                    ));
                }
                tx.execute(
                    &format!("INSERT OR IGNORE INTO {table} (value, link) VALUES (?1, '')"),
                    params![name],
                )
                .map_err(|e| CalibreError::Sql(format!("ensure {label}: {e}")))?;
                let value_id: i64 = tx
                    .query_row(
                        &format!("SELECT id FROM {table} WHERE value = ?1"),
                        params![name],
                        |r| r.get(0),
                    )
                    .map_err(|e| CalibreError::Sql(format!("find {label}: {e}")))?;
                tx.execute(
                    &format!("INSERT INTO {link_table} (book, value, extra) VALUES (?1, ?2, ?3)"),
                    params![book, value_id, index],
                )
                .map_err(|e| CalibreError::Sql(format!("link {label}: {e}")))?;
            } else {
                let values: Vec<String> = match value {
                    Value::String(text) => vec![text.clone()],
                    Value::Array(list) => list
                        .iter()
                        .map(|item| {
                            item.as_str()
                                .filter(|text| !text.trim().is_empty())
                                .map(str::to_string)
                                .ok_or_else(|| {
                                    CalibreError::Invalid(format!("{label} expects text values"))
                                })
                        })
                        .collect::<Result<Vec<_>>>()?,
                    _ => {
                        return Err(CalibreError::Invalid(format!(
                            "{label} expects text or a list of text"
                        )))
                    }
                };
                for text in values {
                    tx.execute(
                        &format!("INSERT OR IGNORE INTO {table} (value, link) VALUES (?1, '')"),
                        params![text],
                    )
                    .map_err(|e| CalibreError::Sql(format!("ensure {label}: {e}")))?;
                    let value_id: i64 = tx
                        .query_row(
                            &format!("SELECT id FROM {table} WHERE value = ?1"),
                            params![text],
                            |r| r.get(0),
                        )
                        .map_err(|e| CalibreError::Sql(format!("find {label}: {e}")))?;
                    tx.execute(
                        &format!(
                            "INSERT OR IGNORE INTO {link_table} (book, value) VALUES (?1, ?2)"
                        ),
                        params![book, value_id],
                    )
                    .map_err(|e| CalibreError::Sql(format!("link {label}: {e}")))?;
                }
            }
        }
    } else {
        let clear = value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty());
        if clear {
            tx.execute(
                &format!("DELETE FROM {table} WHERE book = ?1"),
                params![book],
            )
            .map_err(|e| CalibreError::Sql(format!("clear {label}: {e}")))?;
        } else {
            let sql_value = match column.datatype.as_str() {
                "bool" => rusqlite::types::Value::Integer(i64::from(value.as_bool().ok_or_else(
                    || CalibreError::Invalid(format!("{label} expects true/false")),
                )?)),
                "int" | "rating" => {
                    let number = value.as_i64().ok_or_else(|| {
                        CalibreError::Invalid(format!("{label} expects an integer"))
                    })?;
                    if column.datatype == "rating" && !(0..=10).contains(&number) {
                        return Err(CalibreError::Invalid(
                            "rating must be between 0 and 10".into(),
                        ));
                    }
                    rusqlite::types::Value::Integer(number)
                }
                "float" => rusqlite::types::Value::Real(
                    value.as_f64().filter(|n| n.is_finite()).ok_or_else(|| {
                        CalibreError::Invalid(format!("{label} expects a number"))
                    })?,
                ),
                "datetime" => rusqlite::types::Value::Text(
                    value
                        .as_str()
                        .ok_or_else(|| {
                            CalibreError::Invalid(format!("{label} expects a date string"))
                        })?
                        .to_string(),
                ),
                "comments" | "text" => rusqlite::types::Value::Text(
                    value
                        .as_str()
                        .ok_or_else(|| CalibreError::Invalid(format!("{label} expects text")))?
                        .to_string(),
                ),
                _ => {
                    return Err(CalibreError::Invalid(format!(
                        "{label} is not an editable scalar column"
                    )))
                }
            };
            tx.execute(
                &format!("INSERT OR REPLACE INTO {table} (book, value) VALUES (?1, ?2)"),
                params![book, sql_value],
            )
            .map_err(|e| CalibreError::Sql(format!("set {label}: {e}")))?;
        }
    }
    tx.commit()
        .map_err(|e| CalibreError::Sql(format!("commit {label}: {e}")))?;
    Ok(())
}

/// Read the extended metadata for one book, or `None` if the book is gone.
pub fn get_book_metadata(conn: &Connection, id: i64) -> Result<Option<BookMetadata>> {
    let last_modified: Option<String> = conn
        .query_row(
            "SELECT last_modified FROM books WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("book {id} last_modified: {e}")))?;
    let Some(last_modified) = last_modified else {
        return Ok(None);
    };

    let publisher: Option<String> = conn
        .query_row(
            "SELECT p.name FROM books_publishers_link l
             JOIN publishers p ON p.id = l.publisher WHERE l.book = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("book {id} publisher: {e}")))?;

    let comments: Option<String> = conn
        .query_row(
            "SELECT text FROM comments WHERE book = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("book {id} comments: {e}")))?;

    let languages = {
        let mut stmt = conn
            .prepare(
                "SELECT l.lang_code FROM books_languages_link bl
                 JOIN languages l ON l.id = bl.lang_code
                 WHERE bl.book = ?1 ORDER BY bl.item_order, l.lang_code",
            )
            .map_err(|e| CalibreError::Sql(format!("prepare languages: {e}")))?;
        let rows = stmt
            .query_map(params![id], |r| r.get::<_, String>(0))
            .map_err(|e| CalibreError::Sql(format!("book {id} languages: {e}")))?;
        collect_strings(rows)?
    };

    let identifiers = {
        let mut stmt = conn
            .prepare("SELECT type, val FROM identifiers WHERE book = ?1 ORDER BY type")
            .map_err(|e| CalibreError::Sql(format!("prepare identifiers: {e}")))?;
        let rows = stmt
            .query_map(params![id], |r| {
                Ok(MetadataIdentifier {
                    scheme: r.get(0)?,
                    value: r.get(1)?,
                })
            })
            .map_err(|e| CalibreError::Sql(format!("book {id} identifiers: {e}")))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| CalibreError::Sql(format!("read identifiers: {e}")))?
    };

    Ok(Some(BookMetadata {
        publisher,
        languages,
        identifiers,
        comments,
        last_modified: Some(last_modified),
    }))
}

/// Apply a partial edit in one transaction.
///
/// Every field is validated before the transaction opens, so a bad series index
/// cannot leave the authors changed. The expected `last_modified` is checked
/// inside the same transaction as the write, which closes the window between
/// "read current" and "write" that a separate check would leave open.
pub fn update_book_metadata(conn: &Connection, id: i64, edit: &BookEdit) -> Result<BookMetadata> {
    let title = edit.title.as_deref().map(str::trim).map(str::to_string);
    if let Some(title) = title.as_deref() {
        if title.is_empty() {
            return Err(CalibreError::Invalid("title must not be empty".into()));
        }
    }
    if let Some(index) = edit.series_index {
        if !index.is_finite() || index < 0.0 {
            return Err(CalibreError::Invalid(
                "series index must be a finite non-negative number".into(),
            ));
        }
    }
    let authors = edit.authors.as_deref().map(clean_list).transpose()?;
    let tags = edit.tags.as_deref().map(clean_list).transpose()?;
    let languages = edit.languages.as_deref().map(clean_list).transpose()?;
    let publisher = edit
        .publisher
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let comments = edit
        .comments
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty());
    let identifiers = match edit.identifiers.as_deref() {
        Some(values) => Some(clean_identifiers(values)?),
        None => None,
    };

    // `BEGIN IMMEDIATE` takes the write lock before the conflict check, so a
    // competing writer cannot commit between the check and the first write.
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(|e| CalibreError::Sql(format!("begin edit: {e}")))?;

    let current: Option<String> = tx
        .query_row(
            "SELECT last_modified FROM books WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("book {id} last_modified: {e}")))?;
    let Some(current) = current else {
        return Err(CalibreError::Invalid(format!("book {id} does not exist")));
    };
    if let Some(expected) = edit.expected_modified.as_deref() {
        if expected != current {
            return Err(CalibreError::Invalid(format!(
                "book {id} changed since it was loaded (expected {expected}, found {current})"
            )));
        }
    }

    if let Some(title) = title.as_deref() {
        tx.execute(
            "UPDATE books SET title = ?2 WHERE id = ?1",
            params![id, title],
        )
        .map_err(|e| CalibreError::Sql(format!("update title: {e}")))?;
    }
    if let Some(index) = edit.series_index {
        tx.execute(
            "UPDATE books SET series_index = ?2 WHERE id = ?1",
            params![id, index],
        )
        .map_err(|e| CalibreError::Sql(format!("update series index: {e}")))?;
    }

    if let Some(series) = edit.series.as_deref() {
        if series.trim().is_empty() {
            tx.execute("DELETE FROM books_series_link WHERE book = ?1", params![id])
                .map_err(|e| CalibreError::Sql(format!("clear series: {e}")))?;
            tx.execute(
                "UPDATE books SET series_index = 1.0 WHERE id = ?1",
                params![id],
            )
            .map_err(|e| CalibreError::Sql(format!("reset series index: {e}")))?;
        } else {
            let series = series.trim();
            let series_id = ensure_series(&tx, series)?;
            tx.execute("DELETE FROM books_series_link WHERE book = ?1", params![id])
                .map_err(|e| CalibreError::Sql(format!("replace series: {e}")))?;
            tx.execute(
                "INSERT INTO books_series_link (book, series) VALUES (?1, ?2)",
                params![id, series_id],
            )
            .map_err(|e| CalibreError::Sql(format!("link series: {e}")))?;
        }
    }

    if let Some(authors) = authors.as_deref() {
        tx.execute(
            "DELETE FROM books_authors_link WHERE book = ?1",
            params![id],
        )
        .map_err(|e| CalibreError::Sql(format!("clear authors: {e}")))?;
        for author in authors {
            let author_id = ensure_author(&tx, author)?;
            link_author(&tx, id, author_id)?;
        }
    }

    if let Some(tags) = tags.as_deref() {
        tx.execute("DELETE FROM books_tags_link WHERE book = ?1", params![id])
            .map_err(|e| CalibreError::Sql(format!("clear tags: {e}")))?;
        for tag in tags {
            let tag_id = ensure_tag(&tx, tag)?;
            link_tag(&tx, id, tag_id)?;
        }
    }

    if edit.publisher.is_some() {
        tx.execute(
            "DELETE FROM books_publishers_link WHERE book = ?1",
            params![id],
        )
        .map_err(|e| CalibreError::Sql(format!("clear publisher: {e}")))?;
        if let Some(publisher_name) = publisher {
            let publisher_id = ensure_publisher(&tx, publisher_name)?;
            tx.execute(
                "INSERT INTO books_publishers_link (book, publisher) VALUES (?1, ?2)",
                params![id, publisher_id],
            )
            .map_err(|e| CalibreError::Sql(format!("link publisher: {e}")))?;
        }
    }

    if let Some(languages) = languages.as_deref() {
        tx.execute(
            "DELETE FROM books_languages_link WHERE book = ?1",
            params![id],
        )
        .map_err(|e| CalibreError::Sql(format!("clear languages: {e}")))?;
        for (order, language) in languages.iter().enumerate() {
            let language_id = ensure_language(&tx, language)?;
            tx.execute(
                "INSERT INTO books_languages_link (book, lang_code, item_order)
                 VALUES (?1, ?2, ?3)",
                params![id, language_id, order as i64],
            )
            .map_err(|e| CalibreError::Sql(format!("link language: {e}")))?;
        }
    }

    if let Some(identifiers) = identifiers.as_deref() {
        tx.execute("DELETE FROM identifiers WHERE book = ?1", params![id])
            .map_err(|e| CalibreError::Sql(format!("clear identifiers: {e}")))?;
        for identifier in identifiers {
            add_identifier(&tx, id, &identifier.scheme, &identifier.value)?;
        }
    }

    if let Some(raw_comments) = edit.comments.as_deref() {
        if let Some(comments) = comments {
            set_comment(&tx, id, comments)?;
        } else if raw_comments.trim().is_empty() {
            tx.execute("DELETE FROM comments WHERE book = ?1", params![id])
                .map_err(|e| CalibreError::Sql(format!("clear comments: {e}")))?;
        }
    }

    tx.execute(
        "UPDATE books SET last_modified = strftime('%Y-%m-%d %H:%M:%f','now') WHERE id = ?1",
        params![id],
    )
    .map_err(|e| CalibreError::Sql(format!("touch book: {e}")))?;
    mark_dirty(&tx, id)?;
    tx.commit()
        .map_err(|e| CalibreError::Sql(format!("commit edit: {e}")))?;
    // Keep the additive index current without making the edit depend on it.
    let _ = fts::index_book(conn, id);

    get_book_metadata(conn, id)?
        .ok_or_else(|| CalibreError::Invalid(format!("book {id} vanished during the edit")))
}

fn clean_list(values: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() {
            return Err(CalibreError::Invalid(
                "empty values are not allowed in a list field".into(),
            ));
        }
        if !out.iter().any(|v| v == value) {
            out.push(value.to_string());
        }
    }
    Ok(out)
}

fn clean_identifiers(values: &[MetadataIdentifier]) -> Result<Vec<MetadataIdentifier>> {
    let mut out: Vec<MetadataIdentifier> = Vec::new();
    for value in values {
        let scheme = value.scheme.trim().to_lowercase();
        let value = value.value.trim();
        if scheme.is_empty() || value.is_empty() {
            return Err(CalibreError::Invalid(
                "identifier scheme and value must be non-empty".into(),
            ));
        }
        // Calibre keys identifiers by (book, type), so a second value for one
        // scheme would silently replace the first. Rejecting the duplicate is
        // the only outcome that does not lose one of them.
        if out.iter().any(|i| i.scheme == scheme) {
            return Err(CalibreError::Invalid(format!(
                "duplicate identifier scheme {scheme:?}"
            )));
        }
        out.push(MetadataIdentifier {
            scheme,
            value: value.to_string(),
        });
    }
    Ok(out)
}

/// Replace a book's cover from an image file.
///
/// The image's own magic bytes decide the extension, so a JPEG named `.png`
/// does not produce a `cover.png` that no viewer can open. The file is written
/// next to the book because that is where Calibre looks, and `has_cover` is set
/// only after the rename succeeds.
pub fn set_cover(conn: &Connection, library_root: &Path, book: i64, source: &Path) -> Result<()> {
    let bytes = std::fs::read(source)
        .map_err(|e| CalibreError::Io(format!("read {}: {e}", source.display())))?;
    let extension = match cover_extension(&bytes) {
        Some(extension) => extension,
        None => {
            return Err(CalibreError::Invalid(format!(
                "{} is not a JPEG, PNG, GIF or WebP image",
                source.display()
            )))
        }
    };

    let book_path: String = conn
        .query_row("SELECT path FROM books WHERE id = ?1", params![book], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| CalibreError::Sql(format!("book {book} path: {e}")))?
        .ok_or_else(|| CalibreError::Invalid(format!("book {book} does not exist")))?;
    if book_path.trim().is_empty() {
        return Err(CalibreError::Invalid(
            "import the book before setting a cover".into(),
        ));
    }
    if Path::new(&book_path).is_absolute()
        || Path::new(&book_path)
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CalibreError::Invalid(format!(
            "book {book} has an unsafe path {book_path:?}"
        )));
    }

    let book_dir = library_root.join(&book_path);
    std::fs::create_dir_all(&book_dir)
        .map_err(|e| CalibreError::Io(format!("create {}: {e}", book_dir.display())))?;
    let dest = book_dir.join(format!("cover.{extension}"));
    let tmp = book_dir.join(format!("cover.{extension}.tmp"));
    std::fs::write(&tmp, &bytes)
        .map_err(|e| CalibreError::Io(format!("write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, &dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        CalibreError::Io(format!("rename {}: {e}", dest.display()))
    })?;

    // A stale cover in another format would leave Calibre showing the old
    // image on some paths. One cover per book is Calibre's own model.
    for other in ["jpg", "png", "gif", "webp"] {
        if other == extension {
            continue;
        }
        let _ = std::fs::remove_file(book_dir.join(format!("cover.{other}")));
    }

    conn.execute(
        "UPDATE books SET has_cover = 1,
                          last_modified = strftime('%Y-%m-%d %H:%M:%f','now')
         WHERE id = ?1",
        params![book],
    )
    .map_err(|e| CalibreError::Sql(format!("set has_cover: {e}")))?;
    mark_dirty(conn, book)?;
    Ok(())
}

fn cover_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"GIF8") {
        Some("gif")
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Find or create a series. Calibre keys it on `name`, case-insensitively.
pub fn ensure_series(conn: &Connection, name: &str) -> Result<i64> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CalibreError::Invalid("series name is empty".into()));
    }
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM series WHERE name = ?1",
            params![name],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("find series: {e}")))?
    {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO series (name, sort, link) VALUES (?1, ?2, '')",
        params![name, name],
    )
    .map_err(|e| CalibreError::Sql(format!("insert series: {e}")))?;
    Ok(conn.last_insert_rowid())
}

/// Formats recorded for a book, from Calibre's `data` table plus our
/// additive `book_sources` rows.
///
/// Calibre stores only format *names* in `data` — never a path. A path
/// only exists in `book_sources`, which is additive, so a book Calibre created
/// and this app has not imported yet legitimately has no source rows. The
/// format is still listed, with no path and `Missing` state, so the UI can show
/// "EPUB (not imported)" rather than hiding the format — the same information
/// Calibre itself shows.
///
/// Works on a library this app has never written to, because `book_sources`
/// legitimately does not exist there yet.
pub fn list_sources(conn: &Connection, book: i64) -> Result<Vec<BookSource>> {
    let mut out: Vec<BookSource> = Vec::new();

    // From our additive table: these have real paths. Its absence is normal for
    // a library that has not been extended yet, so it is not an error.
    if additive::is_applied(conn) {
        let mut stmt = conn
            .prepare(
                "SELECT book, format, kind, path, size, mtime_ns, content_hash,
                        state, superseded_by, confidence
                 FROM book_sources WHERE book = ?1 ORDER BY format COLLATE NOCASE",
            )
            .map_err(|e| CalibreError::Sql(format!("prepare book_sources: {e}")))?;
        let rows = stmt
            .query_map(params![book], |r| {
                Ok(BookSource {
                    book: r.get(0)?,
                    format: r.get(1)?,
                    kind: SourceKind::parse(&r.get::<_, String>(2)?)
                        .unwrap_or(SourceKind::Reference),
                    path: r.get::<_, String>(3)?.into(),
                    size: r.get(4)?,
                    mtime_ns: r.get(5)?,
                    content_hash: r.get(6)?,
                    state: SourceState::parse(&r.get::<_, String>(7)?)
                        .unwrap_or(SourceState::Missing),
                    superseded_by: r.get(8)?,
                    confidence: r.get(9)?,
                })
            })
            .map_err(|e| CalibreError::Sql(format!("query book_sources: {e}")))?;
        for row in rows {
            out.push(row.map_err(|e| CalibreError::Sql(format!("read source: {e}")))?);
        }
    }

    // From Calibre's own table: the formats that exist in the library, with no
    // path, for any format the additive table did not already describe.
    for f in calibre_formats(conn, book)? {
        if out.iter().any(|s| s.format.eq_ignore_ascii_case(&f.format)) {
            continue;
        }
        out.push(BookSource {
            book,
            format: f.format,
            kind: SourceKind::Reference,
            // Calibre records that the format exists but never where the file
            // is, so there is no path to report until this app imports it.
            path: PathBuf::new(),
            size: f.uncompressed_size,
            // Calibre keeps no mtime in `data`; 0 means "unknown", which is why
            // this is not Option.
            mtime_ns: 0,
            content_hash: String::new(),
            state: SourceState::Missing,
            superseded_by: None,
            confidence: 0.0,
        });
    }

    out.sort_by(|a, b| a.format.cmp(&b.format));
    Ok(out)
}

/// Format names Calibre knows about for a book, from the `data` table.
///
/// `data` is one row per format — `(id, book, format, uncompressed_size,
/// name)` — not a JSON blob table. It carries the format name and size but
/// **never a path**: Calibre's library owns its files and records only that
/// they exist in the library dir. A path only ever exists in our additive
/// `book_sources`, which is exactly why a Calibre-created book legitimately
/// has no source rows until this app imports it.
pub fn calibre_formats(conn: &Connection, book: i64) -> Result<Vec<FormatRow>> {
    let mut stmt = conn
        .prepare(
            "SELECT format, uncompressed_size, name FROM data
             WHERE book = ?1 ORDER BY format COLLATE NOCASE",
        )
        .map_err(|e| CalibreError::Sql(format!("prepare data: {e}")))?;
    let rows = stmt
        .query_map(params![book], |r| {
            Ok(FormatRow {
                format: r.get::<_, String>(0)?.to_uppercase(),
                uncompressed_size: r.get(1)?,
                name: r.get(2)?,
            })
        })
        .map_err(|e| CalibreError::Sql(format!("query data: {e}")))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| CalibreError::Sql(format!("read data row: {e}")))?);
    }
    Ok(out)
}

/// One row of Calibre's `data` table: a format that exists in the library.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FormatRow {
    /// Uppercase format id, e.g. `EPUB`.
    pub format: String,
    pub uncompressed_size: i64,
    /// Calibre's internal name for this file, relative to the library dir.
    /// Not a usable absolute path — the library root is implied.
    pub name: String,
}

/// Record a format in Calibre's `data` table.
///
/// Calibre keeps `data` consistent with `books` by trigger; this writes the
/// row and lets the trigger validate the foreign key rather than reimplementing
/// the check.
pub fn add_format(
    conn: &Connection,
    book: i64,
    format: &str,
    name: &str,
    uncompressed_size: i64,
) -> Result<()> {
    let format = format.trim().to_uppercase();
    if format.is_empty() || name.trim().is_empty() {
        return Err(CalibreError::Invalid(
            "format and name must be non-empty".into(),
        ));
    }
    conn.execute(
        "INSERT OR REPLACE INTO data (book, format, uncompressed_size, name)
         VALUES (?1, ?2, ?3, ?4)",
        params![book, format, uncompressed_size, name],
    )
    .map_err(|e| CalibreError::Sql(format!("add format: {e}")))?;
    Ok(())
}

/// Calibre's own per-book dirty flag (`metadata_dirtied`).
///
/// Calibre uses this to decide what still needs re-indexing; writes that do
/// not set it leave Calibre showing stale search results until it is
/// restarted. Cheap to set, so we always do.
pub fn mark_dirty(conn: &Connection, book: i64) -> Result<()> {
    // Real Calibre shape: `(id, book)` with `UNIQUE(book)` — the id is the
    // book's own id, and a book is either dirty or not.
    conn.execute(
        "INSERT OR IGNORE INTO metadata_dirtied (id, book) VALUES (?1, ?1)",
        params![book],
    )
    .map_err(|e| CalibreError::Sql(format!("mark dirty: {e}")))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/// Insert a book into Calibre's `books` table, unmodified.
///
/// Returns the new id. Calibre's `books_pages_link_create_trigger` fires on
/// insert, so we do not create that link row ourselves — doing both would
/// violate the link table's uniqueness.
pub fn insert_book(
    conn: &Connection,
    title: &str,
    sort: Option<&str>,
    // Calibre's `books.author_sort` column — a free-text display column, NOT an
    // author. Real authors live in `authors` and are attached with
    // `link_author`; setting this does not create one.
    author_sort: Option<&str>,
    // `None` lets Calibre's own trigger assign one.
    uuid: Option<&str>,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO books (title, sort, author_sort, uuid, timestamp, last_modified)
         VALUES (?1, ?2, ?3, ?4, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        params![title, sort, author_sort, uuid],
    )
    .map_err(|e| CalibreError::Sql(format!("insert book: {e}")))?;
    Ok(conn.last_insert_rowid())
}

/// Update a book's own columns. `None` leaves a column alone.
pub fn update_book(
    conn: &Connection,
    id: i64,
    title: Option<&str>,
    sort: Option<&str>,
    series_index: Option<f64>,
) -> Result<bool> {
    let n = conn
        .execute(
            "UPDATE books
             SET title = COALESCE(?2, title),
                 sort = COALESCE(?3, sort),
                 series_index = COALESCE(?4, series_index),
                 last_modified = CURRENT_TIMESTAMP
             WHERE id = ?1",
            params![id, title, sort, series_index],
        )
        .map_err(|e| CalibreError::Sql(format!("update book {id}: {e}")))?;
    Ok(n > 0)
}

/// Delete a book row. Calibre's own delete trigger removes the link rows.
///
/// This removes **metadata only**. Whether any file on disk is also removed is
/// decided by the caller's `book_sources` rows, never here — the app must not
/// delete a file it does not own (spec §3.3).
pub fn delete_book(conn: &Connection, id: i64) -> Result<bool> {
    let n = conn
        .execute("DELETE FROM books WHERE id = ?1", params![id])
        .map_err(|e| CalibreError::Sql(format!("delete book {id}: {e}")))?;
    Ok(n > 0)
}

/// Find or create an author, returning its id.
///
/// Calibre keys authors by name and sorts separately; reusing an existing row
/// is what keeps "the same author" from becoming two authors.
pub fn ensure_author(conn: &Connection, name: &str) -> Result<i64> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CalibreError::Invalid("author name is empty".into()));
    }
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM authors WHERE name = ?1",
            params![name],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("find author: {e}")))?
    {
        return Ok(id);
    }
    // Calibre's default sort is a comma-inverted form of the name.
    let sort = author_sort_default(name);
    conn.execute(
        "INSERT INTO authors (name, sort, link) VALUES (?1, ?2, '')",
        params![name, sort],
    )
    .map_err(|e| CalibreError::Sql(format!("insert author: {e}")))?;
    Ok(conn.last_insert_rowid())
}

/// Calibre's author-sort convention: `Last, First`.
fn author_sort_default(name: &str) -> String {
    match name.split_once(", ") {
        Some((last, first)) => format!("{last}, {first}"),
        None => match name.rsplit_once(' ') {
            Some((first, last)) => format!("{last}, {first}"),
            None => name.to_string(),
        },
    }
}

/// Link a book to an author. Calibre's own `link` column tracks the order.
pub fn link_author(conn: &Connection, book: i64, author: i64) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO books_authors_link (book, author) VALUES (?1, ?2)",
        params![book, author],
    )
    .map_err(|e| CalibreError::Sql(format!("link author: {e}")))?;
    Ok(())
}

/// Find or create a publisher, returning its id.
///
/// Calibre's `books_publishers_link` is `UNIQUE(book)`: one publisher per book.
/// This finds or creates the row and leaves the replacement decision to the
/// caller, which can delete the old link first.
pub fn ensure_publisher(conn: &Connection, name: &str) -> Result<i64> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CalibreError::Invalid("publisher name is empty".into()));
    }
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM publishers WHERE name = ?1",
            params![name],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("find publisher: {e}")))?
    {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO publishers (name, sort, link) VALUES (?1, ?2, '')",
        params![name, name],
    )
    .map_err(|e| CalibreError::Sql(format!("insert publisher: {e}")))?;
    Ok(conn.last_insert_rowid())
}

/// Set a book's publisher, replacing any existing one.
pub fn link_publisher(conn: &Connection, book: i64, publisher: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM books_publishers_link WHERE book = ?1",
        params![book],
    )
    .map_err(|e| CalibreError::Sql(format!("clear publisher: {e}")))?;
    conn.execute(
        "INSERT INTO books_publishers_link (book, publisher) VALUES (?1, ?2)",
        params![book, publisher],
    )
    .map_err(|e| CalibreError::Sql(format!("link publisher: {e}")))?;
    Ok(())
}

/// Find or create a language, returning its id. Calibre stores the code in
/// `languages.lang_code` (`en`, `fr`, `en-US`) and keys it with `UNIQUE`.
pub fn ensure_language(conn: &Connection, code: &str) -> Result<i64> {
    let code = code.trim();
    if code.is_empty() {
        return Err(CalibreError::Invalid("language code is empty".into()));
    }
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM languages WHERE lang_code = ?1",
            params![code],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| CalibreError::Sql(format!("find language: {e}")))?
    {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO languages (lang_code, link) VALUES (?1, '')",
        params![code],
    )
    .map_err(|e| CalibreError::Sql(format!("insert language: {e}")))?;
    Ok(conn.last_insert_rowid())
}

/// Link a book to a language. `item_order` keeps a book's languages ordered;
/// the first language is 0, a second is 1.
pub fn link_language(conn: &Connection, book: i64, language: i64) -> Result<()> {
    let order: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(item_order) + 1, 0) FROM books_languages_link WHERE book = ?1",
            params![book],
            |r| r.get(0),
        )
        .map_err(|e| CalibreError::Sql(format!("language order: {e}")))?;
    conn.execute(
        "INSERT OR IGNORE INTO books_languages_link (book, lang_code, item_order)
         VALUES (?1, ?2, ?3)",
        params![book, language, order],
    )
    .map_err(|e| CalibreError::Sql(format!("link language: {e}")))?;
    Ok(())
}

/// Set a book's description. Calibre keeps one comment per book
/// (`comments.book` is `UNIQUE`), so this replaces rather than appends.
pub fn set_comment(conn: &Connection, book: i64, text: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO comments (book, text) VALUES (?1, ?2)
         ON CONFLICT(book) DO UPDATE SET text = excluded.text",
        params![book, text],
    )
    .map_err(|e| CalibreError::Sql(format!("set comment: {e}")))?;
    Ok(())
}

/// Find or create a tag.
pub fn ensure_tag(conn: &Connection, name: &str) -> Result<i64> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CalibreError::Invalid("tag name is empty".into()));
    }
    if let Some(id) = conn
        .query_row("SELECT id FROM tags WHERE name = ?1", params![name], |r| {
            r.get::<_, i64>(0)
        })
        .optional()
        .map_err(|e| CalibreError::Sql(format!("find tag: {e}")))?
    {
        return Ok(id);
    }
    conn.execute("INSERT INTO tags (name) VALUES (?1)", params![name])
        .map_err(|e| CalibreError::Sql(format!("insert tag: {e}")))?;
    Ok(conn.last_insert_rowid())
}

/// Link a book to a tag.
pub fn link_tag(conn: &Connection, book: i64, tag: i64) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO books_tags_link (book, tag) VALUES (?1, ?2)",
        params![book, tag],
    )
    .map_err(|e| CalibreError::Sql(format!("link tag: {e}")))?;
    Ok(())
}

/// Attach an identifier (isbn, ao3, …) to a book.
///
/// Add (or replace) an identifier for a book.
///
/// Calibre's constraint is `UNIQUE(book, type)` — one identifier per scheme per
/// book — so a second identifier of the same scheme **replaces** the first.
/// `INSERT OR REPLACE` rather than `OR IGNORE`: ignoring would leave a stale
/// value in place while reporting success, which is how a book ends up with the
/// wrong ISBN and nothing in the logs to explain it.
pub fn add_identifier(conn: &Connection, book: i64, scheme: &str, val: &str) -> Result<()> {
    let scheme = scheme.trim().to_lowercase();
    let val = val.trim();
    if scheme.is_empty() || val.is_empty() {
        return Err(CalibreError::Invalid(
            "identifier scheme and val must be non-empty".into(),
        ));
    }
    conn.execute(
        "INSERT OR REPLACE INTO identifiers (book, type, val) VALUES (?1, ?2, ?3)",
        params![book, scheme, val],
    )
    .map_err(|e| CalibreError::Sql(format!("add identifier: {e}")))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn authors_by_book(conn: &Connection) -> Result<HashMap<i64, Vec<String>>> {
    let mut stmt = conn
        .prepare(
            "SELECT l.book, a.name FROM books_authors_link l
             JOIN authors a ON a.id = l.author ORDER BY a.name COLLATE NOCASE",
        )
        .map_err(|e| CalibreError::Sql(format!("prepare authors: {e}")))?;
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| CalibreError::Sql(format!("query authors: {e}")))?;
    for row in rows {
        let (book, name) = row.map_err(|e| CalibreError::Sql(format!("read author: {e}")))?;
        map.entry(book).or_default().push(name);
    }
    Ok(map)
}

fn author_names_for(conn: &Connection, book: i64) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare(
            "SELECT a.name FROM books_authors_link l JOIN authors a ON a.id = l.author
             WHERE l.book = ?1 ORDER BY a.name COLLATE NOCASE",
        )
        .map_err(|e| CalibreError::Sql(format!("prepare book authors: {e}")))?;
    let rows = stmt
        .query_map(params![book], |r| r.get::<_, String>(0))
        .map_err(|e| CalibreError::Sql(format!("query book authors: {e}")))?;
    collect_strings(rows)
}

fn tag_names_for(conn: &Connection, book: i64) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare(
            "SELECT t.name FROM books_tags_link l JOIN tags t ON t.id = l.tag
             WHERE l.book = ?1 ORDER BY t.name COLLATE NOCASE",
        )
        .map_err(|e| CalibreError::Sql(format!("prepare book tags: {e}")))?;
    let rows = stmt
        .query_map(params![book], |r| r.get::<_, String>(0))
        .map_err(|e| CalibreError::Sql(format!("query book tags: {e}")))?;
    collect_strings(rows)
}

fn tags_by_book(conn: &Connection) -> Result<HashMap<i64, Vec<String>>> {
    let mut stmt = conn
        .prepare(
            "SELECT l.book, t.name FROM books_tags_link l JOIN tags t ON t.id = l.tag
             ORDER BY t.name COLLATE NOCASE",
        )
        .map_err(|e| CalibreError::Sql(format!("prepare tags: {e}")))?;
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| CalibreError::Sql(format!("query tags: {e}")))?;
    for row in rows {
        let (book, name) = row.map_err(|e| CalibreError::Sql(format!("read tag: {e}")))?;
        map.entry(book).or_default().push(name);
    }
    Ok(map)
}

fn series_for(conn: &Connection, book: i64) -> Result<Option<String>> {
    conn.query_row(
        "SELECT s.name FROM books_series_link l JOIN series s ON s.id = l.series
         WHERE l.book = ?1",
        params![book],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(|e| CalibreError::Sql(format!("query series: {e}")))
}

fn series_by_book(conn: &Connection) -> Result<HashMap<i64, String>> {
    let mut stmt = conn
        .prepare("SELECT l.book, s.name FROM books_series_link l JOIN series s ON s.id = l.series")
        .map_err(|e| CalibreError::Sql(format!("prepare series: {e}")))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| CalibreError::Sql(format!("query series: {e}")))?;
    let mut map = HashMap::new();
    for row in rows {
        let (book, name) = row.map_err(|e| CalibreError::Sql(format!("read series: {e}")))?;
        map.insert(book, name);
    }
    Ok(map)
}

fn collect_strings(rows: impl Iterator<Item = rusqlite::Result<String>>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| CalibreError::Sql(format!("read string: {e}")))?);
    }
    Ok(out)
}

/// Calibre stores timestamps as text. It has used several formats over the
/// years, so this accepts what a real library contains rather than one shape.
pub fn parse_calibre_time(s: Option<&str>) -> Option<SystemTime> {
    let s = s?.trim();
    if s.is_empty() {
        return None;
    }
    // "YYYY-MM-DD HH:MM:SS[.fff][+ZZ:ZZ]" — lexically comparable, so the
    // common case is a string compare against the epoch rather than a parse.
    let (date_part, time_part) = s.split_once(' ').unwrap_or((s, "00:00:00"));
    // Calibre writes its own columns with an offset ("…:24.558228+00:00").
    // The offset is not part of the seconds: without this the fraction failed
    // to parse and every timestamp lost its seconds.
    let time_part = time_part
        .trim_end_matches('Z')
        .split(['+', '-'])
        .next()
        .unwrap_or(time_part);
    let mut d = date_part.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    let mut t = time_part.split(':');
    let hh: i64 = t.next().unwrap_or("0").parse().unwrap_or(0);
    let mm: i64 = t.next().unwrap_or("0").parse().unwrap_or(0);
    let ss: f64 = t.next().unwrap_or("0").parse().unwrap_or(0.0);

    if !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from civil epoch (Howard Hinnant's algorithm).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    let secs = days * 86_400 + hh * 3_600 + mm * 60 + ss as i64;
    if secs < 0 {
        return None;
    }
    Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64))
}

/// Row helper: read an optional string column as `Option<String>`.
#[allow(dead_code)]
fn opt_string(r: &Row<'_>) -> rusqlite::Result<Option<String>> {
    r.get(0)
}

/// All authors in the library.
pub fn list_authors(conn: &Connection) -> Result<Vec<Author>> {
    let mut stmt = conn
        .prepare("SELECT id, name, sort, link FROM authors ORDER BY sort COLLATE NOCASE")
        .map_err(|e| CalibreError::Sql(format!("prepare list authors: {e}")))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Author {
                id: r.get(0)?,
                name: r.get(1)?,
                sort: r.get(2)?,
                link: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            })
        })
        .map_err(|e| CalibreError::Sql(format!("query list authors: {e}")))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| CalibreError::Sql(format!("read author: {e}")))?);
    }
    Ok(out)
}

/// All tags in the library.
pub fn list_tags(conn: &Connection) -> Result<Vec<Tag>> {
    let mut stmt = conn
        .prepare("SELECT id, name FROM tags ORDER BY name COLLATE NOCASE")
        .map_err(|e| CalibreError::Sql(format!("prepare list tags: {e}")))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Tag {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })
        .map_err(|e| CalibreError::Sql(format!("query list tags: {e}")))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| CalibreError::Sql(format!("read tag: {e}")))?);
    }
    Ok(out)
}

/// Identifiers attached to a book.
pub fn list_identifiers(conn: &Connection, book: i64) -> Result<Vec<Identifier>> {
    let mut stmt = conn
        .prepare("SELECT id, book, type, val FROM identifiers WHERE book = ?1 ORDER BY type, val")
        .map_err(|e| CalibreError::Sql(format!("prepare identifiers: {e}")))?;
    let rows = stmt
        .query_map(params![book], |r| {
            Ok(Identifier {
                id: r.get(0)?,
                book: r.get(1)?,
                scheme: r.get(2)?,
                val: r.get(3)?,
            })
        })
        .map_err(|e| CalibreError::Sql(format!("query identifiers: {e}")))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| CalibreError::Sql(format!("read identifier: {e}")))?);
    }
    Ok(out)
}

pub use additive::apply as apply_additive_schema;
/// Re-exported so callers do not need to know the module layout.
pub use additive::DDL as ADDITIVE_SCHEMA;

/// Create Calibre's schema, tolerating objects that already exist.
///
/// A "CREATE with no IF NOT EXISTS" failure is expected when the database is
/// already initialised; anything else is a real error and is reported. The
/// approach is to retry statement by statement rather than rewriting the
/// extracted SQL to add `IF NOT EXISTS` everywhere — the schema file is a
/// verbatim copy of what Calibre has, and that is worth preserving so it can be
/// re-extracted and diffed against a Calibre upgrade.
fn init_schema(conn: &Connection) -> Result<()> {
    match conn.execute_batch(CREATE_SCHEMA) {
        Ok(()) => Ok(()),
        Err(_first_batch_error) => {
            // Not idempotent as a batch, so apply it one statement at a time and
            // keep going past the ones that already exist.
            let mut hard_error: Option<rusqlite::Error> = None;
            for stmt in split_sql_statements(CREATE_SCHEMA) {
                if let Err(e) = conn.execute_batch(&stmt) {
                    let msg = e.to_string();
                    let already_exists = msg.contains("already exists");
                    if !already_exists && hard_error.is_none() {
                        hard_error = Some(e);
                    }
                }
            }
            match hard_error {
                Some(e) => Err(CalibreError::Sql(format!("init schema: {e}"))),
                // The batch failed only on pre-existing objects, which is the
                // expected outcome for an already-initialised library.
                None => Ok(()),
            }
        }
    }
}

/// Split a SQL script into individual statements.
///
/// `sqlite3` can execute a whole script, but there is no way to resume it after
/// one statement fails, and re-running the batch to find the next failure would
/// fail on the same statement forever. Splitting on `;` at end of line is
/// sufficient here because `calibre_schema.sql` is machine-extracted: it
/// contains no string literals with embedded semicolons, and no triggers or
/// `BEGIN...END` bodies (Calibre keeps those in Python).
fn split_sql_statements(script: &str) -> Vec<String> {
    script
        .split(';')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.lines().all(|l| l.trim_start().starts_with("--")))
        .map(|s| format!("{s};"))
        .collect()
}

const CREATE_SCHEMA: &str = include_str!("calibre_schema.sql");

/// Calibre 9.15's `PRAGMA user_version`. A library we create has to advertise
/// the same value a real one does, or Calibre treats it as an old library and
/// runs its own migrations over our work.
const CALIBRE_USER_VERSION: i64 = 27;

/// The oldest Calibre layout this build reads. v27 is the fixture and v28 is
/// what current Calibre upgrades it to; anything older is Calibre's job to
/// migrate, not ours to guess at.
pub const MINIMUM_SCHEMA_VERSION: i64 = 27;

// ---------------------------------------------------------------------------
// Library — an owned, open Calibre library
// ---------------------------------------------------------------------------

/// An open Calibre library.
///
/// This exists because [`rusqlite::Connection`] is `!Sync`, and a Tauri app
/// keeps its state in something that must be `Send + Sync`. The crate's
/// functions stay free functions over `&Connection` — the newtype only owns the
/// connection and the path, so there is exactly one way to hold a library and
/// no method here duplicates a query.
pub struct Library {
    conn: Connection,
    path: PathBuf,
    read_only: bool,
}

impl Library {
    /// Open an existing library, read-write. See [`open_library`].
    pub fn open(path: &Path) -> Result<Self> {
        let conn = open_library(path)?;
        // Opening writable is the point at which additive tables may be
        // brought up to date. Every statement is IF NOT EXISTS, Calibre
        // ignores these tables, and a read-only open deliberately skips this.
        additive::apply(&conn)?;
        Ok(Self {
            conn,
            path: path.to_path_buf(),
            read_only: false,
        })
    }

    /// Open an existing library read-only. See [`open_library_read_only`].
    pub fn open_read_only(path: &Path) -> Result<Self> {
        Ok(Self {
            conn: open_library_read_only(path)?,
            path: path.to_path_buf(),
            read_only: true,
        })
    }

    /// Create a library Calibre itself can open. See [`create_library`].
    pub fn create(path: &Path) -> Result<Self> {
        Ok(Self {
            conn: create_library(path)?,
            path: path.to_path_buf(),
            read_only: false,
        })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether this library was opened without write access.
    ///
    /// Commands that would write check this to give "this library is read-only"
    /// instead of SQLite's raw "attempt to write a readonly database".
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// This library's book count, from Calibre's `meta` view.
    pub fn book_count(&self) -> Result<i64> {
        count_books(&self.conn)
    }
}

// ---------------------------------------------------------------------------
// Paging
// ---------------------------------------------------------------------------

/// The most books one page may return.
///
/// A bound the caller cannot exceed by accident. An unbounded `LIMIT` is a
/// request for the whole library in memory, and a 50k-book library serialised
/// into a webview hangs the UI.
pub const PAGE_MAX_LIMIT: i64 = 500;

/// Total number of books, via Calibre's `meta` view.
pub fn count_books(conn: &Connection) -> Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM meta", [], |r| r.get(0))
        .map_err(|e| CalibreError::Sql(format!("count books: {e}")))
}

/// One page of books, ordered as Calibre orders them.
///
/// Reads through the `meta` view rather than joining the tables by hand.
/// `meta` is the view Calibre's own UI reads, so using it is what makes our
/// listing and Calibre's listing incapable of disagreeing.
///
/// `meta` calls `sortconcat()`, a Calibre-registered SQL function, so this only
/// works on a connection that has been through [`open_library`] /
/// [`create_library`]. See `tests/meta_view.rs`.
pub fn list_books_page(conn: &Connection, limit: i64, offset: i64) -> Result<Vec<Book>> {
    // Clamp rather than trust: a negative offset is a client bug, and letting
    // it through would make SQLite treat it as "from the end of the table".
    let limit = limit.clamp(1, PAGE_MAX_LIMIT);
    let offset = offset.max(0);

    // The `meta` view's real columns are:
    //   id, title, authors, publisher, rating, timestamp, size, tags, comments,
    //   series, series_index, sort, author_sort, formats, path, pubdate, uuid
    //
    // It has NO `has_cover` -- that lives on `books` -- and it aggregates
    // authors, tags, formats and path into single columns via `sortconcat()`.
    // Those aggregates are the point: one row per book, with the relations
    // already resolved, instead of a query per relation per row.
    let mut stmt = conn
        .prepare(
            "SELECT id, title, sort, timestamp, pubdate, series_index,
                    author_sort, uuid, authors, tags, series, formats
             FROM meta ORDER BY sort, title LIMIT ?1 OFFSET ?2",
        )
        .map_err(|e| CalibreError::Sql(format!("prepare books page: {e}")))?;

    let rows = stmt
        .query_map(params![limit, offset], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, f64>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, Option<String>>(10)?,
                r.get::<_, Option<String>>(11)?,
            ))
        })
        .map_err(|e| CalibreError::Sql(format!("query books page: {e}")))?;

    let mut out = Vec::new();
    for row in rows {
        let (
            id,
            title,
            sort,
            timestamp,
            pubdate,
            series_index,
            author_sort,
            uuid,
            authors,
            tags,
            series,
            formats,
        ) = row.map_err(|e| CalibreError::Sql(format!("read book row: {e}")))?;
        out.push(Book {
            id,
            title,
            sort,
            author_sort,
            timestamp: parse_calibre_time(timestamp.as_deref()),
            pubdate: parse_calibre_time(pubdate.as_deref()),
            series_index,
            uuid,
            // `has_cover` is not in `meta`; a list row does not show covers, and
            // selecting from `books` for it would be a per-row lookup to fill a
            // field the list does not display.
            has_cover: false,
            sources: Vec::new(),
            authors: split_aggregate(authors.as_deref()),
            tags: split_aggregate(tags.as_deref()),
            series: series.filter(|s| !s.is_empty()),
        });
        // `formats` is read to prove the column is queryable on a list page;
        // the Book carries per-format detail in `sources`, which a list row
        // does not load.
        let _ = formats;
    }
    Ok(out)
}

/// Split one of `meta`'s aggregated columns into its parts.
///
/// The separator is a plain comma, because that is what Calibre's `Concatenate`
/// uses: `Concatenate(sep=',')` is the default it is constructed with, and
/// `finalize` does `','.join(ctxt)` (Calibre `src/calibre/db/backend.py`).
///
/// Two things follow, and both are load-bearing:
///
/// * It is **not** a unit separator or any other control character. An earlier
///   version here split on `\x1f`, which never matched, so every multi-valued
///   column came back as a single element — a book with two tags reported one
///   tag named `"classic,tolkien"`. That is worse than an error: it displays
///   plausible and is wrong.
/// * `calibredb list` shows `classic, tolkien`, with a space. The space is
///   added by Calibre's table formatter, not stored. Splitting on `", "` would
///   therefore work for tags and silently fail for any value containing a comma.
///
/// Empty parts are dropped so a NULL or empty aggregate yields no elements
/// rather than one empty string.
fn split_aggregate(value: Option<&str>) -> Vec<String> {
    let Some(v) = value else {
        return Vec::new();
    };
    v.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}
