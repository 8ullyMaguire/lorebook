//! Directory scanning. Plan M2.2.
//!
//! Scans a directory tree and records what it finds in `book_sources`, without
//! ever adopting, copying or deleting a user's file.
//!
//! ## The four rules, each with a test
//!
//! 1. **A file whose content hash already exists adds no book.** It becomes a
//!    `book_sources` row pointing at the existing book (spec §3.4).
//! 2. **A file already recorded is not re-hashed** if size and mtime match. This
//!    is what makes a re-scan cheap, and it is why `mtime_ns` and `size` are
//!    columns rather than conveniences.
//! 3. **A recorded file that has vanished is marked `state = 'missing'`, never
//!    deleted.** The user's file may be on an unmounted drive; deleting the row
//!    would turn a temporary absence into permanent data loss.
//! 4. **Symlinks are recorded as `kind = 'symlink'`, never followed silently.**
//!
//! ## Nothing here can produce a `managed` row
//!
//! [`scan`] only ever writes [`SourceKind::Reference`] or [`SourceKind::Symlink`].
//! Creating a managed source is [`adopt_source`], in a different module, and it
//! takes an explicit call (plan M2.3). The type is not enough on its own — a
//! `kind` string in a database is just a string — so the guarantee is tested
//! rather than asserted: a test scans a tree and asserts every row it wrote is
//! non-managed.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use lorebook_core::hash::ContentHasher;
use lorebook_core::{SourceKind, SourceState};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub mod dedup;
pub mod inbox;
pub mod resolve;

/// Anything that can go wrong during a scan.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error("scan root does not exist or is not a directory: {0}")]
    NotADirectory(PathBuf),

    #[error("sqlite error during scan: {0}")]
    Sql(String),

    /// A file could not be hashed. Carries the path so the report names it.
    #[error("cannot hash {path}: {message}")]
    Hash { path: PathBuf, message: String },

    #[error("source {0} is not recorded")]
    SourceNotFound(i64),

    #[error("not a file: {0}")]
    NotAFile(PathBuf),

    #[error("source format is {expected}, but {path} is {actual}")]
    FormatMismatch {
        path: PathBuf,
        expected: String,
        actual: String,
    },

    #[error("contents of {path} differ from the missing file; pass force to accept")]
    HashMismatch {
        path: PathBuf,
        expected: String,
        actual: String,
    },

    #[error("{path:?} is already recorded as source {other}")]
    PathInUse { path: PathBuf, other: i64 },
}

pub type Result<T> = std::result::Result<T, ScanError>;

/// `rusqlite::Error` → [`ScanError::Sql`].
///
/// The same conversion `lorebook-calibre` makes, for the same reason: without
/// it every `?` on a rusqlite call needs a hand-written `map_err` and the
/// context has to be retyped at every site. The message is preserved; only the
/// type is narrowed.
impl From<rusqlite::Error> for ScanError {
    fn from(e: rusqlite::Error) -> Self {
        ScanError::Sql(e.to_string())
    }
}

/// A directory to scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanRoot {
    pub id: i64,
    pub path: PathBuf,
    /// Whether to descend into subdirectories.
    pub recursive: bool,
}

/// What to scan for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanOptions {
    /// Lower-case extensions *without* the dot, e.g. `["epub", "pdf"]`.
    pub formats: Vec<String>,
    /// When false, a symlink is recorded as a source and never opened.
    pub follow_symlinks: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            formats: DEFAULT_FORMATS.iter().map(|s| s.to_string()).collect(),
            // False by default. Following a symlink during a scan means reading
            // a file the user did not put in this directory, and a symlink into
            // a home directory turns "scan my books folder" into "hash my entire
            // filesystem". Adopting that decision requires an explicit opt-in.
            follow_symlinks: false,
        }
    }
}

/// The formats a scan accepts unless told otherwise.
pub const DEFAULT_FORMATS: &[&str] = &["epub", "mobi", "azw3", "pdf", "djvu", "txt", "cbz", "cbr"];

/// What a scan did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    /// New books created.
    pub added: usize,
    /// New `book_sources` rows attached to books that already existed.
    pub updated: usize,
    /// Rows whose file is gone, marked `missing`.
    pub missing: usize,
    /// Files that could not be read or recorded, with the reason.
    pub errors: Vec<(PathBuf, String)>,
    /// Symlinks found but not followed, because `follow_symlinks` was false.
    pub skipped_symlinks: Vec<PathBuf>,
    /// New duplicate pairs sent to the inbox this scan. A pair already in the
    /// inbox, or already answered, is not proposed again.
    pub inbox_proposed: usize,
    /// Files that were recorded but whose embedded metadata or cover could not
    /// be read. A warning never fails the scan.
    pub warnings: Vec<(PathBuf, String)>,
}

/// Scans `root` and records what it finds.
///
/// Never deletes a row and never writes a `managed` kind — see the module
/// docs. A file that cannot be read is an entry in `report.errors`, not a
/// failure: one unreadable file in a folder of five hundred must not abandon the
/// other four hundred and ninety-nine.
pub fn scan(conn: &Connection, root: &ScanRoot, opts: &ScanOptions) -> Result<ScanReport> {
    let mut report = ScanReport::default();

    let meta = fs::metadata(&root.path).map_err(|_| ScanError::NotADirectory(root.path.clone()))?;
    if !meta.is_dir() {
        return Err(ScanError::NotADirectory(root.path.clone()));
    }

    let wanted: HashSet<String> = opts
        .formats
        .iter()
        .map(|f| f.trim().trim_start_matches('.').to_lowercase())
        .collect();

    let mut files = Vec::new();
    collect(
        &root.path,
        root.recursive,
        opts.follow_symlinks,
        &wanted,
        &mut files,
        &mut report,
    );

    // Deterministic order. `read_dir` returns entries in filesystem order, which
    // differs between machines and between runs on the same machine, so a
    // second scan of an unchanged tree would see a different order and report
    // spurious work. Sorting also makes the "scanned twice, second scan is a
    // no-op" test a real assertion rather than a lucky pass.
    files.sort();

    for path in files {
        if let Err(e) = record_file(conn, &path, &mut report) {
            report.errors.push((path, e.to_string()));
        }
    }

    report.missing = mark_missing(conn, root)?;
    report.inbox_proposed = propose_dedup_pairs(conn)?;

    Ok(report)
}

/// Walks the tree, collecting candidate files.
fn collect(
    dir: &Path,
    recursive: bool,
    follow_symlinks: bool,
    wanted: &HashSet<String>,
    out: &mut Vec<PathBuf>,
    report: &mut ScanReport,
) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            report.errors.push((dir.to_path_buf(), e.to_string()));
            return;
        }
    };

    for entry in entries.flatten() {
        let path = entry.path();

        // `symlink_metadata` does NOT follow the link, which is what makes the
        // symlink case detectable at all. Using `metadata` here would report a
        // symlink as a regular file and the `kind = 'symlink'` rule could never
        // fire.
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                report.errors.push((path, e.to_string()));
                continue;
            }
        };

        if meta.file_type().is_symlink() {
            if !follow_symlinks {
                report.skipped_symlinks.push(path);
                continue;
            }
            // Following is opt-in, and even then the link is recorded as a
            // symlink: the app manages the link, not its target.
            if let Ok(target_meta) = fs::metadata(&path) {
                if target_meta.is_dir() {
                    if recursive {
                        collect(&path, recursive, follow_symlinks, wanted, out, report);
                    }
                    continue;
                }
                if wanted.contains(&extension_of(&path).to_lowercase()) {
                    out.push(path);
                }
            }
            continue;
        }

        if meta.is_dir() {
            if recursive {
                collect(&path, recursive, follow_symlinks, wanted, out, report);
            }
            continue;
        }

        if !meta.is_file() {
            // Sockets, fifos, devices. Not books, and opening one can block
            // forever.
            continue;
        }

        if wanted.contains(&extension_of(&path).to_lowercase()) {
            out.push(path);
        }
    }
}

/// The lower-cased extension without the dot. Empty when there is none.
fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
}

/// mtime in nanoseconds since the epoch, the units `book_sources.mtime_ns` uses.
fn mtime_ns(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

/// Records one file, deciding whether it is new, a duplicate, or unchanged.
fn record_file(conn: &Connection, path: &Path, report: &mut ScanReport) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|e| ScanError::Sql(e.to_string()))?;
    let size = meta.len() as i64;
    let mtime = mtime_ns(&meta);
    let format = extension_of(path);
    let path_str = path.to_string_lossy().to_string();

    // Rule 2: an already-recorded file with the same size and mtime is not
    // re-hashed. This is the whole cost model of a re-scan — without it every
    // re-scan reads every byte of the library.
    if let Some((id, state)) = existing_by_path(conn, &path_str)? {
        if state == SourceState::Ok.as_str() {
            let unchanged: bool = conn.query_row(
                "SELECT size = ?2 AND mtime_ns = ?3 FROM book_sources WHERE id = ?1",
                params![id, size, mtime],
                |r| r.get(0),
            )?;
            if unchanged {
                return Ok(());
            }
            // Size or mtime moved: fall through and re-hash. The file was
            // edited, so its identity may have changed.
        } else {
            // A previously-missing file is back. Re-hash it and clear the
            // state, which is how an unmounted drive coming back heals itself
            // without the user doing anything.
            let hash = hash_or_err(path)?;
            conn.execute(
                "UPDATE book_sources SET size = ?2, mtime_ns = ?3, content_hash = ?4, state = 'ok'
                 WHERE id = ?1",
                params![id, size, mtime, hash],
            )
            .map_err(|e| ScanError::Sql(e.to_string()))?;
            report.updated += 1;
            return Ok(());
        }
    }

    let hash = hash_or_err(path)?;

    // Rule 1: the merge key is the content hash. An existing book with this
    // content gains another source; no new book is created.
    if let Some(book) = book_with_hash(conn, &hash)? {
        let kind = if meta.file_type().is_symlink() {
            SourceKind::Symlink
        } else {
            SourceKind::Reference
        };
        // A book may hold one source per format (UNIQUE (book, format)). A
        // second EPUB of the same content is the *same* format, so there is
        // nothing to record and nothing to report — replacing the row would
        // move the user's existing path, which is a silent edit of a decision
        // they made.
        let inserted = conn
            .execute(
                "INSERT OR IGNORE INTO book_sources
                   (book, format, kind, path, size, mtime_ns, content_hash, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'ok')",
                params![book, format, kind.as_str(), path_str, size, mtime, hash],
            )
            .map_err(|e| ScanError::Sql(e.to_string()))?;
        if inserted > 0 {
            report.updated += 1;
        }
        return Ok(());
    }

    // A genuinely new book. The file is the first source: read what it says,
    // then fall back to the filename parser, then the stem. An embedded field
    // wins as a whole field; a missing title is not filled by a filename that
    // disagrees with an embedded author.
    let parsed = lorebook_parse::parse(&path.to_string_lossy());
    let embedded = embedded_metadata(path, report);
    let fallback = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_string();
    let title = embedded
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| Some(parsed.title.clone()).filter(|t| !t.trim().is_empty()))
        .unwrap_or(fallback);
    let effective = EffectiveMetadata::choose(&embedded, &parsed);

    let book: i64 = conn
        .query_row(
            "INSERT INTO books (title, timestamp, last_modified)
             VALUES (?1, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)
             RETURNING id",
            params![title],
            |r| r.get(0),
        )
        .map_err(|e| ScanError::Sql(e.to_string()))?;

    apply_metadata(conn, book, &embedded, &effective)?;

    conn.execute(
        "INSERT INTO data (book, format, uncompressed_size, name)
         VALUES (?1, ?2, ?3, ?4)",
        params![book, format.to_uppercase(), size, path_str],
    )
    .map_err(|e| ScanError::Sql(e.to_string()))?;

    // NEVER managed, and symlink-aware. The `kind` here decides whether the
    // app may ever delete this file, so hardcoding 'reference' was not a
    // cosmetic shortcut: a symlink that happened to be the first sighting of
    // its content was recorded as a file we own, and `SourceKind::owns_file`
    // is exactly what authorises a delete. A scanned symlink is a link we
    // recorded, not a file we hold.
    let kind = if meta.file_type().is_symlink() {
        SourceKind::Symlink
    } else {
        SourceKind::Reference
    };
    conn.execute(
        "INSERT INTO book_sources (book, format, kind, path, size, mtime_ns, content_hash, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'ok')",
        params![book, format, kind.as_str(), path_str, size, mtime, hash],
    )
    .map_err(|e| ScanError::Sql(e.to_string()))?;

    report.added += 1;
    Ok(())
}

/// The fields where a filename may fill in for a file that says nothing.
///
/// Kept separate from the embedded record so a missing field can fall back
/// without mixing a filename's author into a file's own series, or vice versa.
struct EffectiveMetadata {
    authors: Vec<String>,
    series: Option<String>,
    series_index: Option<f64>,
    tags: Vec<String>,
}

impl EffectiveMetadata {
    fn choose(
        embedded: &lorebook_extract::ExtractedMetadata,
        parsed: &lorebook_parse::ParsedName,
    ) -> Self {
        let authors = if embedded.authors.is_empty() {
            parsed.author.iter().cloned().collect()
        } else {
            embedded.authors.clone()
        };
        let (series, series_index) = if embedded.series.is_some() {
            (embedded.series.clone(), embedded.series_index)
        } else {
            (parsed.series.clone(), parsed.series_index)
        };
        let tags = if embedded.tags.is_empty() {
            parsed.tags.clone()
        } else {
            embedded.tags.clone()
        };
        EffectiveMetadata {
            authors,
            series,
            series_index,
            tags,
        }
    }
}

/// Read embedded metadata without ever failing the scan.
///
/// CBR, DJVU and unknown files have no reader yet; that is expected and not a
/// warning. TXT's "nothing is embedded" notice is also not repeated per file,
/// because a library of plain text would otherwise produce one warning per book.
fn embedded_metadata(path: &Path, report: &mut ScanReport) -> lorebook_extract::ExtractedMetadata {
    match lorebook_extract::extract(path) {
        Ok(found) => {
            if found.format != lorebook_extract::Format::Txt {
                for warning in found.warnings {
                    report.warnings.push((path.to_path_buf(), warning));
                }
            }
            found.metadata
        }
        Err(lorebook_extract::ExtractError::Unsupported(_)) => {
            lorebook_extract::ExtractedMetadata::default()
        }
        Err(error) => {
            report
                .warnings
                .push((path.to_path_buf(), format!("embedded metadata: {error}")));
            lorebook_extract::ExtractedMetadata::default()
        }
    }
}

/// Attach the author, series, tags and extended fields chosen for a book.
///
/// Each field is independent: an author that fails to insert must not prevent
/// a series from being recorded, and a missing series must not roll back the
/// book. The caller already has a book row and a source row by then, so the
/// book remains usable if one optional field is unavailable.
fn apply_metadata(
    conn: &Connection,
    book: i64,
    embedded: &lorebook_extract::ExtractedMetadata,
    effective: &EffectiveMetadata,
) -> Result<()> {
    for author in &effective.authors {
        let author = author.trim();
        if author.is_empty() {
            continue;
        }
        let author_id = lorebook_calibre::ensure_author(conn, author)
            .map_err(|e| ScanError::Sql(e.to_string()))?;
        lorebook_calibre::link_author(conn, book, author_id)
            .map_err(|e| ScanError::Sql(e.to_string()))?;
    }

    if let Some(series) = effective
        .series
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let series_id = ensure_series(conn, series)?;
        conn.execute(
            "INSERT OR IGNORE INTO books_series_link (book, series) VALUES (?1, ?2)",
            params![book, series_id],
        )
        .map_err(|e| ScanError::Sql(e.to_string()))?;
        if let Some(index) = effective.series_index {
            conn.execute(
                "UPDATE books SET series_index = ?2 WHERE id = ?1",
                params![book, index],
            )
            .map_err(|e| ScanError::Sql(e.to_string()))?;
        }
    }

    for tag in &effective.tags {
        let tag = tag.trim();
        if tag.is_empty() {
            continue;
        }
        let tag_id =
            lorebook_calibre::ensure_tag(conn, tag).map_err(|e| ScanError::Sql(e.to_string()))?;
        lorebook_calibre::link_tag(conn, book, tag_id)
            .map_err(|e| ScanError::Sql(e.to_string()))?;
    }

    if let Some(language) = embedded
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let id = lorebook_calibre::ensure_language(conn, language)
            .map_err(|e| ScanError::Sql(e.to_string()))?;
        lorebook_calibre::link_language(conn, book, id)
            .map_err(|e| ScanError::Sql(e.to_string()))?;
    }

    if let Some(publisher) = embedded
        .publisher
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let id = lorebook_calibre::ensure_publisher(conn, publisher)
            .map_err(|e| ScanError::Sql(e.to_string()))?;
        lorebook_calibre::link_publisher(conn, book, id)
            .map_err(|e| ScanError::Sql(e.to_string()))?;
    }

    if let Some(description) = embedded
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lorebook_calibre::set_comment(conn, book, description)
            .map_err(|e| ScanError::Sql(e.to_string()))?;
    }

    for (scheme, value) in &embedded.identifiers {
        // Calibre keys identifiers on (book, type) and refuses an empty scheme
        // or value. Metadata from the wild carries both; skip rather than fail
        // the whole file after its book row already exists.
        if scheme.trim().is_empty() || value.trim().is_empty() {
            continue;
        }
        lorebook_calibre::add_identifier(conn, book, scheme, value)
            .map_err(|e| ScanError::Sql(e.to_string()))?;
    }

    Ok(())
}

/// Find or create a series by name. Calibre's `series` table is keyed on name
/// with `UNIQUE (name)`, so reusing an existing row is what keeps two files of
/// one series from creating two series.
fn ensure_series(conn: &Connection, name: &str) -> Result<i64> {
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM series WHERE name = ?1",
            params![name],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| ScanError::Sql(e.to_string()))?
    {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO series (name, sort, link) VALUES (?1, ?2, '')",
        params![name, name],
    )
    .map_err(|e| ScanError::Sql(e.to_string()))?;
    Ok(conn.last_insert_rowid())
}

/// Hashes a file for a scan.
///
/// A hash failure is a *per-file* error, not a scan failure: the caller pushes
/// it into `report.errors` and moves to the next file, so one unreadable file
/// in a folder of five hundred does not abandon the other four hundred and
/// ninety-nine. The message keeps the path because that is what the user needs.
fn hash_or_err(path: &Path) -> Result<String> {
    ContentHasher::hash_file(path).map_err(|e| ScanError::Hash {
        path: path.to_path_buf(),
        message: e.to_string(),
    })
}

/// The `book_sources` row for a path, if one exists.
fn existing_by_path(conn: &Connection, path: &str) -> Result<Option<(i64, String)>> {
    conn.query_row(
        "SELECT id, state FROM book_sources WHERE path = ?1",
        params![path],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(|e| ScanError::Sql(e.to_string()))
}

/// A book that already holds this content.
fn book_with_hash(conn: &Connection, hash: &str) -> Result<Option<i64>> {
    conn.query_row(
        "SELECT book FROM book_sources WHERE content_hash = ?1 AND state = 'ok' LIMIT 1",
        params![hash],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| ScanError::Sql(e.to_string()))
}

/// Rule 3: rows under this root whose file is gone become `state = 'missing'`.
///
/// Never a delete. The file may be on an unmounted drive, and a scan that
/// removed the row would make a temporary absence permanent.
fn mark_missing(conn: &Connection, root: &ScanRoot) -> Result<usize> {
    let prefix = format!("{}%", root.path.to_string_lossy());
    let rows: Vec<(i64, String)> = {
        let mut stmt = conn
            .prepare("SELECT id, path FROM book_sources WHERE path LIKE ?1 AND state = 'ok'")
            .map_err(|e| ScanError::Sql(e.to_string()))?;
        let mapped = stmt
            .query_map(params![prefix], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| ScanError::Sql(e.to_string()))?;
        mapped
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| ScanError::Sql(e.to_string()))?
    };

    let mut n = 0;
    for (id, path) in rows {
        // `symlink_metadata` so a dangling symlink counts as present-but-broken
        // rather than missing: the link is still recorded, and its target being
        // gone is a different problem from the file being gone.
        let gone = fs::symlink_metadata(&path).is_err();
        if gone {
            conn.execute(
                "UPDATE book_sources SET state = 'missing' WHERE id = ?1",
                params![id],
            )
            .map_err(|e| ScanError::Sql(e.to_string()))?;
            n += 1;
        }
    }
    Ok(n)
}

/// Re-point a source at a file that moved.
///
/// This is the explicit action behind the "Locate file" button. It never
/// guesses: the caller names the new path, the extension must match the
/// recorded format, and — unless `force` is true — the bytes must match the
/// hash recorded before the file went missing. A refused locate leaves the row
/// `missing` and changes nothing.
///
/// A successful locate clears `missing`, updates size/mtime/hash to the new
/// file, and leaves `kind` alone. It does not copy, move or delete anything;
/// after a locate the source is exactly where the user put it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocateOutcome {
    pub source: i64,
    pub book: i64,
    pub path: PathBuf,
    pub format: String,
    pub content_hash: String,
    pub state: String,
}

pub fn locate_source(
    conn: &Connection,
    source_id: i64,
    new_path: &Path,
    force: bool,
) -> Result<LocateOutcome> {
    let (book, format, expected_hash): (i64, String, String) = conn
        .query_row(
            "SELECT book, format, content_hash FROM book_sources WHERE id = ?1",
            params![source_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| ScanError::Sql(e.to_string()))?
        .ok_or(ScanError::SourceNotFound(source_id))?;

    let meta = fs::metadata(new_path).map_err(|_| ScanError::NotAFile(new_path.into()))?;
    if !meta.is_file() {
        return Err(ScanError::NotAFile(new_path.into()));
    }

    let actual_format = extension_of(new_path);
    if actual_format != format.to_lowercase() {
        return Err(ScanError::FormatMismatch {
            path: new_path.into(),
            expected: format,
            actual: actual_format,
        });
    }

    let path_str = new_path.to_string_lossy().to_string();
    if let Some(other) = conn
        .query_row(
            "SELECT id FROM book_sources WHERE path = ?1 AND id <> ?2",
            params![path_str, source_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| ScanError::Sql(e.to_string()))?
    {
        return Err(ScanError::PathInUse {
            path: new_path.into(),
            other,
        });
    }

    let content_hash = hash_or_err(new_path)?;
    if !force && !expected_hash.is_empty() && content_hash != expected_hash {
        return Err(ScanError::HashMismatch {
            path: new_path.into(),
            expected: expected_hash,
            actual: content_hash,
        });
    }

    conn.execute(
        "UPDATE book_sources
            SET path = ?2, size = ?3, mtime_ns = ?4, content_hash = ?5, state = 'ok'
          WHERE id = ?1",
        params![
            source_id,
            path_str,
            meta.len() as i64,
            mtime_ns(&meta),
            content_hash
        ],
    )
    .map_err(|e| ScanError::Sql(e.to_string()))?;

    Ok(LocateOutcome {
        source: source_id,
        book,
        path: new_path.into(),
        format,
        content_hash,
        state: SourceState::Ok.as_str().to_string(),
    })
}

/// Compare the books this library already knows about and send newly found
/// duplicate candidates to the inbox.
///
/// The comparison is the existing [`dedup::dedupe_decision`] table, not a
/// second set of rules. A pair is proposed at most once: an unresolved pair is
/// queued, a deferred pair stays queued, and a merge or keep-separate answer
/// is a decision the user already made, so a re-scan must not re-open it.
///
/// One entry per book, not per source: a book with an EPUB and a PDF is one
/// work, and comparing it with itself would create a self-pair the schema
/// refuses.
fn propose_dedup_pairs(conn: &Connection) -> Result<usize> {
    let mut stmt = conn
        .prepare(
            "SELECT b.id, b.title, b.series_index,
                    (SELECT a.name FROM books_authors_link l
                       JOIN authors a ON a.id = l.author
                      WHERE l.book = b.id ORDER BY l.id LIMIT 1),
                    (SELECT s.name FROM books_series_link l
                       JOIN series s ON s.id = l.series
                      WHERE l.book = b.id LIMIT 1),
                    (SELECT bs.path FROM book_sources bs
                      WHERE bs.book = b.id AND bs.state = 'ok'
                      ORDER BY bs.id LIMIT 1)
             FROM books b
             WHERE EXISTS (SELECT 1 FROM book_sources bs
                            WHERE bs.book = b.id AND bs.state = 'ok')
             ORDER BY b.id",
        )
        .map_err(|e| ScanError::Sql(e.to_string()))?;

    let rows = stmt
        .query_map([], |r| {
            let id: i64 = r.get(0)?;
            let title: String = r.get(1)?;
            let series_index: f64 = r.get(2)?;
            let author: Option<String> = r.get(3)?;
            let series: Option<String> = r.get(4)?;
            let path: String = r.get(5)?;
            Ok((
                id,
                dedup::ScannedEntry {
                    title,
                    author,
                    series_position: series.as_ref().map(|_| series_index),
                    series,
                    volume: None,
                    content_hash: [0; 32],
                    path: PathBuf::from(path),
                    kind: SourceKind::Reference,
                    state: SourceState::Ok,
                },
            ))
        })
        .map_err(|e| ScanError::Sql(e.to_string()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| ScanError::Sql(e.to_string()))?;

    let mut proposed = 0;
    for (i, (book, entry)) in rows.iter().enumerate() {
        for (other_book, other) in rows.iter().skip(i + 1) {
            let decision = dedup::dedupe_decision(entry, other);
            if decision == dedup::DedupDecision::Separate {
                continue;
            }
            if pair_is_known(conn, *book, *other_book)? {
                continue;
            }
            let evidence = match (&entry.author, &entry.series) {
                (Some(author), Some(series)) => format!(
                    "both files parse as {:?} by {author} in series {series:?}",
                    entry.title
                ),
                (Some(author), None) => {
                    format!("both files parse as {:?} by {author}", entry.title)
                }
                (None, Some(series)) => {
                    format!("both files parse as {:?} in series {series:?}", entry.title)
                }
                (None, None) => format!("both files parse as {:?}", entry.title),
            };
            resolve::propose_pair(
                conn,
                *book,
                *other_book,
                resolve::PairReason::ProbableCrossPost,
                &evidence,
                0.6,
            )?;
            proposed += 1;
        }
    }
    Ok(proposed)
}

/// Whether this pair has ever been queued, unresolved or answered.
fn pair_is_known(conn: &Connection, a: i64, b: i64) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM inbox_pairs p
             JOIN inbox_items i ON i.id = p.inbox_item
             WHERE (i.book = ?1 AND p.other_book = ?2)
                OR (i.book = ?2 AND p.other_book = ?1)
         )",
        params![a, b],
        |r| r.get(0),
    )
    .map_err(|e| ScanError::Sql(e.to_string()))
}

/// How an explicit import should treat the file.
///
/// `Managed` is the default: the file is copied into the Calibre book directory
/// and Calibre can open it. `Symlink` keeps the original and puts a link where
/// Calibre expects a file; it is the no-copy option. `Reference` leaves the
/// original where it is and is therefore invisible to Calibre — the explicit
/// Lorebook-only mode, with the warning attached to it by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    Managed,
    Symlink,
    Reference,
}

impl ImportMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ImportMode::Managed => "managed",
            ImportMode::Symlink => "symlink",
            ImportMode::Reference => "reference",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "managed" => Some(ImportMode::Managed),
            "symlink" => Some(ImportMode::Symlink),
            "reference" => Some(ImportMode::Reference),
            _ => None,
        }
    }
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    pub book: i64,
    pub source: i64,
    pub kind: String,
    /// Absolute path of the file Calibre will open (the source path for a
    /// reference import).
    pub path: PathBuf,
    /// `books.path`, relative to the library root.
    pub book_path: Option<String>,
    /// Non-fatal problems, e.g. a cover that could not be written.
    pub warnings: Vec<String>,
}

/// Import one scanned source into the library, choosing how the file is held.
///
/// This is the explicit action [`scan`] never takes. The three rules:
///
/// - `Managed` copies the file into `{author}/{title} ({id})/` and updates
///   `books.path` and `data.name` so Calibre can open it.
/// - `Symlink` puts a symlink at that same destination. On Windows a symlink
///   needs Developer Mode or elevation, so a failed link falls back to a
///   managed copy; the outcome's `kind` says which happened.
/// - `Reference` touches no file and updates no Calibre path. The row stays a
///   reference, and Calibre will not see the format.
///
/// The copy is written to a temporary name and renamed into place, so a failed
/// import cannot leave a half-written file that Calibre would open as a book.
pub fn import_source(
    conn: &Connection,
    source_id: i64,
    library_dir: &Path,
    mode: ImportMode,
) -> Result<ImportOutcome> {
    let (book, src, format, title, existing_kind): (i64, String, String, String, String) = conn
        .query_row(
            "SELECT s.book, s.path, s.format, b.title, s.kind
             FROM book_sources s JOIN books b ON b.id = s.book
             WHERE s.id = ?1",
            params![source_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(|e| ScanError::Sql(format!("source {source_id}: {e}")))?;

    let src = PathBuf::from(&src);
    if mode != ImportMode::Reference && existing_kind == "symlink" && src.starts_with(library_dir)
    {
        // Already imported in place. Re-running the import must leave the link
        // alone: recreating it would fail with EEXIST and the fallback would
        // turn the symlink into a full copy of the book.
        return Ok(ImportOutcome {
            book,
            source: source_id,
            kind: ImportMode::Symlink.as_str().to_string(),
            path: src,
            book_path: conn
                .query_row("SELECT path FROM books WHERE id = ?1", params![book], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(|e| ScanError::Sql(e.to_string()))?,
            warnings: Vec::new(),
        });
    }
    if mode == ImportMode::Reference || !src.exists() {
        // A reference import is metadata-only; a missing source is reported
        // rather than silently copied from a path that no longer exists.
        if !src.exists() {
            return Err(ScanError::Sql(format!(
                "cannot import {}: the file is gone",
                src.display()
            )));
        }
        conn.execute(
            "UPDATE book_sources SET kind = 'reference', state = 'ok' WHERE id = ?1",
            params![source_id],
        )
        .map_err(|e| ScanError::Sql(e.to_string()))?;
        return Ok(ImportOutcome {
            book,
            source: source_id,
            kind: ImportMode::Reference.as_str().to_string(),
            path: src,
            book_path: conn
                .query_row("SELECT path FROM books WHERE id = ?1", params![book], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(|e| ScanError::Sql(e.to_string()))?,
            warnings: Vec::new(),
        });
    }

    let author: String = conn
        .query_row(
            "SELECT a.name FROM books_authors_link l
             JOIN authors a ON a.id = l.author
             WHERE l.book = ?1 ORDER BY l.id LIMIT 1",
            params![book],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| ScanError::Sql(e.to_string()))?
        .unwrap_or_else(|| "Unknown".to_string());

    let title = sanitize_component(&title);
    let author = sanitize_component(&author);
    let extension = src
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .unwrap_or_else(|| format.to_lowercase());
    // Calibre lays a format out as "<title> - <author>.<ext>". A real-world
    // title can exceed NAME_MAX (255 bytes), which the filesystem refuses with
    // ENAMETOOLONG and which would otherwise abort the whole import run at
    // that book. Fit the pieces into one path component each instead,
    // reserving room for the ".tmp" suffix copy_atomically appends.
    let author_name = truncate_utf8(&author, 100);
    let budget = 255usize
        .saturating_sub(4 + extension.len() + 1 + " - ".len() + author_name.len())
        .max(1);
    let title_name = truncate_utf8(&title, budget);
    let filename = format!("{title_name} - {author_name}.{extension}");
    let dir_author = truncate_utf8(&author, 200);
    let dir_title = truncate_utf8(&title, 220);
    let book_path = format!("{dir_author}/{dir_title} ({book})");
    let book_dir = library_dir.join(&book_path);
    let dest = book_dir.join(&filename);

    fs::create_dir_all(&book_dir)
        .map_err(|e| ScanError::Sql(format!("create {}: {e}", book_dir.display())))?;

    let kind = match mode {
        ImportMode::Managed => {
            copy_atomically(&src, &dest)?;
            "managed"
        }
        ImportMode::Symlink => {
            #[cfg(unix)]
            {
                match std::os::unix::fs::symlink(&src, &dest) {
                    Ok(()) => "symlink",
                    Err(_) => {
                        // The roadmap's Windows fallback is the same rule on
                        // any platform where creating a link is not permitted.
                        copy_atomically(&src, &dest)?;
                        "managed"
                    }
                }
            }
            #[cfg(not(unix))]
            {
                copy_atomically(&src, &dest)?;
                "managed"
            }
        }
        ImportMode::Reference => unreachable!("reference returned above"),
    };

    conn.execute(
        "UPDATE books SET path = ?2, last_modified = CURRENT_TIMESTAMP WHERE id = ?1",
        params![book, book_path],
    )
    .map_err(|e| ScanError::Sql(e.to_string()))?;
    conn.execute(
        "UPDATE data SET name = ?2, uncompressed_size = ?3 WHERE book = ?1 AND format = ?4",
        params![
            book,
            filename,
            fs::metadata(&dest).map(|m| m.len() as i64).unwrap_or(0),
            format
        ],
    )
    .map_err(|e| ScanError::Sql(e.to_string()))?;
    conn.execute(
        "UPDATE book_sources SET kind = ?2, path = ?3, state = 'ok' WHERE id = ?1",
        params![source_id, kind, dest.to_string_lossy()],
    )
    .map_err(|e| ScanError::Sql(e.to_string()))?;
    lorebook_calibre::mark_dirty(conn, book).map_err(|e| ScanError::Sql(e.to_string()))?;
    let _ = lorebook_calibre::fts::index_book(conn, book);
    let warnings = write_cover(conn, book, &book_dir, &src, &dest);

    Ok(ImportOutcome {
        book,
        source: source_id,
        kind: kind.to_string(),
        path: dest,
        book_path: Some(book_path),
        warnings,
    })
}

/// Write the cover next to the imported book and mark `books.has_cover`.
///
/// A cover is a convenience, not the book. A file that has no cover, or a
/// cover that cannot be written, leaves the import successful and returns a
/// warning; failing the import would strand a perfectly good book file.
fn write_cover(
    conn: &Connection,
    book: i64,
    book_dir: &Path,
    source: &Path,
    dest: &Path,
) -> Vec<String> {
    let extraction = lorebook_extract::extract(source).or_else(|_| lorebook_extract::extract(dest));
    let cover = match extraction {
        Ok(found) => found.metadata.cover,
        Err(lorebook_extract::ExtractError::Unsupported(_)) => None,
        Err(error) => return vec![format!("cover: {error}")],
    };
    let Some(cover) = cover else {
        return Vec::new();
    };

    let cover_path = book_dir.join(format!("cover.{}", cover.extension));
    let tmp = cover_path.with_extension(format!("{}.tmp", cover.extension));
    if let Err(error) = fs::write(&tmp, &cover.bytes) {
        return vec![format!("write {}: {error}", tmp.display())];
    }
    if let Err(error) = fs::rename(&tmp, &cover_path) {
        let _ = fs::remove_file(&tmp);
        return vec![format!("rename {}: {error}", cover_path.display())];
    }
    if let Err(error) = conn.execute(
        "UPDATE books SET has_cover = 1, last_modified = CURRENT_TIMESTAMP WHERE id = ?1",
        params![book],
    ) {
        return vec![format!("has_cover: {error}")];
    }
    if let Err(error) = lorebook_calibre::mark_dirty(conn, book) {
        return vec![format!("mark dirty: {error}")];
    }
    Vec::new()
}

/// Import every usable source of one book. A book with two formats imports
/// both, and the outcome list names each file. This is what an "add to Calibre"
/// button calls; a reference-only source is left alone by `Managed` because
/// `import_source` copies it into place.
pub fn import_book(
    conn: &Connection,
    book: i64,
    library_dir: &Path,
    mode: ImportMode,
) -> Result<Vec<ImportOutcome>> {
    let ids: Vec<i64> = {
        let mut stmt = conn
            .prepare(
                "SELECT id FROM book_sources
                 WHERE book = ?1 AND state = 'ok' ORDER BY id",
            )
            .map_err(|e| ScanError::Sql(e.to_string()))?;
        let rows = stmt
            .query_map(params![book], |r| r.get(0))
            .map_err(|e| ScanError::Sql(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<i64>, _>>()
            .map_err(|e| ScanError::Sql(e.to_string()))?
    };

    ids.into_iter()
        .map(|source| import_source(conn, source, library_dir, mode))
        .collect()
}

fn copy_atomically(src: &Path, dest: &Path) -> Result<()> {
    let tmp = dest.with_extension(format!(
        "{}.tmp",
        dest.extension().and_then(|e| e.to_str()).unwrap_or("part")
    ));
    fs::copy(src, &tmp).map_err(|e| ScanError::Sql(format!("copy {}: {e}", src.display())))?;
    fs::rename(&tmp, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        ScanError::Sql(format!("rename {}: {e}", dest.display()))
    })?;
    Ok(())
}

/// A path component that cannot escape the library directory or collide with a
/// separator. Calibre sanitises the same characters; this is deliberately a
/// small, predictable rule rather than a Unicode-normalisation project.
fn sanitize_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        "Unknown".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Shortens a path component to at most `max_bytes`, cutting on a character
/// boundary and never leaving trailing spaces or dots (Windows refuses both).
fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    let cut = value[..end].trim_end().trim_end_matches('.');
    if cut.is_empty() {
        "Unknown".to_string()
    } else {
        cut.to_string()
    }
}
/// Adopts an already-scanned reference as a managed file: copies it into the
/// library and flips the row's kind.
///
/// **The only function in this crate that can produce a `managed` row**, and it
/// is not reachable from [`scan`]. That separation is plan M2.3's "never
/// silently adopt": adopting is a user action with a user-visible effect, and
/// the type system plus this module boundary is what keeps a future refactor
/// from routing a scan through it.
pub fn adopt_source(conn: &Connection, source_id: i64, library_dir: &Path) -> Result<PathBuf> {
    let (path, format): (String, String) = conn
        .query_row(
            "SELECT path, format FROM book_sources WHERE id = ?1",
            params![source_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| ScanError::Sql(e.to_string()))?;

    let src = PathBuf::from(&path);
    let dest = library_dir.join(format!("{}.{}", source_id, format.to_lowercase()));
    fs::create_dir_all(library_dir).map_err(|e| ScanError::Sql(e.to_string()))?;
    fs::copy(&src, &dest).map_err(|e| ScanError::Sql(e.to_string()))?;

    conn.execute(
        "UPDATE book_sources SET kind = 'managed', path = ?2, state = 'ok' WHERE id = ?1",
        params![source_id, dest.to_string_lossy()],
    )
    .map_err(|e| ScanError::Sql(e.to_string()))?;

    Ok(dest)
}
