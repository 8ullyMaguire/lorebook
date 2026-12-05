//! The library plugin for Lorebook.
//!
//! The plugin owns the open Calibre library and publishes it as a service, so
//! callers never hold a second copy of the open connection. Every action that
//! used to be a bespoke Tauri command is a command in the kernel registry.

use lorebook_calibre::{Library, PAGE_MAX_LIMIT};
use lorebook_core::Book;
use lorebook_kernel::{
    CommandError, CommandInvocation, CommandRegistry, CommandSpec, Context, EventBus, KernelError,
    Plugin, ServiceName,
};
use lorebook_template::Template;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;
use thiserror::Error;

/// The recent-libraries file. `LOREBOOK_RECENT_FILE` exists so a test can
/// point it at a temp dir instead of the user's data directory.
fn recent_file() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("LOREBOOK_RECENT_FILE") {
        return std::path::PathBuf::from(path);
    }
    dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("lorebook")
        .join("recent.json")
}

/// Read the recent list. A missing or corrupt file is an empty list, not an
/// error: recents are convenience, and a failed convenience must not block an
/// open.
pub fn recent_libraries() -> Vec<String> {
    read_recent(&recent_file())
}

fn read_recent(file: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .unwrap_or_default()
}

fn record_recent(path: &std::path::Path) {
    let file = recent_file();
    record_recent_in(&file, path);
}

fn record_recent_in(file: &std::path::Path, path: &std::path::Path) {
    let path = path.to_string_lossy().into_owned();
    let mut recent = read_recent(file);
    recent.retain(|other| other != &path);
    recent.insert(0, path);
    recent.truncate(20);
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(
        file,
        serde_json::to_string_pretty(&recent).unwrap_or_else(|_| "[]".into()),
    );
}

/// Metadata suggestions with a small in-process cache. Cache scope is the
/// process because a suggestion depends only on (provider, query); keys are
/// never cached, so changing a key takes effect immediately.
type SuggestionCache = std::collections::HashMap<
    (String, String),
    (std::time::Instant, Vec<lorebook_metadata::Suggestion>),
>;

pub struct MetadataService {
    registry: lorebook_metadata::Registry,
    cache: std::sync::Mutex<SuggestionCache>,
}

impl MetadataService {
    pub fn new(override_json: Option<&str>) -> Result<Self, lorebook_metadata::MetadataError> {
        let registry = match override_json {
            Some(text) => lorebook_metadata::Registry::from_json(text)?,
            None => match std::env::var("LOREBOOK_PROVIDERS_JSON") {
                Ok(text) => lorebook_metadata::Registry::from_json(&text)?,
                Err(_) => lorebook_metadata::Registry::builtin()?,
            },
        };
        Ok(Self {
            registry,
            cache: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    pub fn providers(&self) -> &[lorebook_metadata::ProviderSpec] {
        self.registry.specs()
    }

    pub fn search(
        &self,
        provider: &str,
        query: &str,
        key: Option<&str>,
    ) -> Result<Vec<lorebook_metadata::Suggestion>, lorebook_metadata::MetadataError> {
        let cache_key = (provider.to_string(), query.trim().to_lowercase());
        if let Some((at, suggestions)) = self
            .cache
            .lock()
            .expect("metadata cache poisoned")
            .get(&cache_key)
        {
            if at.elapsed() < std::time::Duration::from_secs(300) {
                return Ok(suggestions.clone());
            }
        }
        let suggestions = self.registry.search(provider, query, key)?;
        self.cache
            .lock()
            .expect("metadata cache poisoned")
            .insert(cache_key, (std::time::Instant::now(), suggestions.clone()));
        Ok(suggestions)
    }
}

/// Errors from the library service. The Calibre error is kept transparent
/// because its messages are what the user sees.
fn chapters_from_conversion(source: &Path) -> Result<Vec<lorebook_extract::Chapter>, LibraryError> {
    let dir = tempfile::tempdir()
        .map_err(|e| LibraryError::Unsupported(format!("temporary directory: {e}")))?;
    let epub = dir.path().join("reader.epub");
    let output = std::process::Command::new("ebook-convert")
        .arg(source)
        .arg(&epub)
        .output()
        .map_err(|e| LibraryError::Unsupported(format!("ebook-convert not available: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(LibraryError::Unsupported(format!(
            "ebook-convert failed: {}",
            stderr.trim()
        )));
    }
    if !epub.exists() {
        return Err(LibraryError::Unsupported(
            "ebook-convert produced no EPUB".into(),
        ));
    }
    lorebook_extract::reader_chapters(&epub).map_err(|e| LibraryError::Unsupported(e.to_string()))
}

#[derive(Debug, Error)]
pub enum LibraryError {
    #[error(transparent)]
    Calibre(#[from] lorebook_calibre::CalibreError),
    #[error("no library is open")]
    NoLibrary,
    #[error("book {0} is not in the library")]
    NoBook(i64),
    #[error("the library is open read-only")]
    ReadOnly,
    #[error("library lock poisoned")]
    Poisoned,
    #[error("profile: {0}")]
    Profile(String),
    #[error("{0}")]
    Unsupported(String),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChainStep {
    command: String,
    #[serde(default)]
    args: Value,
}

fn parse_steps(value: &Value) -> Result<Vec<ChainStep>, CommandError> {
    let steps: Vec<ChainStep> = serde_json::from_value(value.clone())
        .map_err(|e| CommandError::InvalidArgs(format!("steps: {e}")))?;
    if steps.is_empty() {
        return Err(CommandError::InvalidArgs("steps is empty".into()));
    }
    if steps.iter().any(|step| step.command.starts_with("chain.")) {
        return Err(CommandError::InvalidArgs(
            "a chain cannot call another chain".into(),
        ));
    }
    Ok(steps)
}

fn run_steps(
    commands: &CommandRegistry,
    steps: &[ChainStep],
    context: &HashMap<String, String>,
) -> Result<Value, CommandError> {
    let mut results = Vec::with_capacity(steps.len());
    for (index, step) in steps.iter().enumerate() {
        let args = render_chain_value(&step.args, context);
        let result = commands.invoke(&step.command, args).map_err(|e| {
            CommandError::Handler(format!("step {} ({}): {e}", index + 1, step.command))
        })?;
        results.push(result);
    }
    Ok(json!({ "steps": results.len(), "results": results }))
}

/// Render `{field}` placeholders in string arguments, recursively. A string
/// that is not a valid template is passed through unchanged, so JSON payloads
/// and regular expressions containing braces do not become parse failures.
fn render_chain_value(value: &Value, context: &HashMap<String, String>) -> Value {
    match value {
        Value::String(text) => Template::parse(text)
            .map(|template| Value::String(template.render(context)))
            .unwrap_or_else(|_| value.clone()),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| render_chain_value(item, context))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), render_chain_value(item, context)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn chain_context(invocation: &CommandInvocation) -> HashMap<String, String> {
    invocation
        .args
        .get("context")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

/// Every library this process has open. The active path decides which one a
/// command sees; the rest stay open so switching does not re-read metadata.db.
#[derive(Default)]
struct OpenLibraries {
    active: Option<std::path::PathBuf>,
    libraries: std::collections::HashMap<std::path::PathBuf, Library>,
}

impl OpenLibraries {
    fn active(&self) -> Result<&Library, LibraryError> {
        let path = self.active.as_ref().ok_or(LibraryError::NoLibrary)?;
        self.libraries.get(path).ok_or(LibraryError::NoLibrary)
    }
}

fn library_key(path: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The open libraries, owned by the plugin. A caller gets the service and runs
/// a closure; it never gets a `Library` itself, so it cannot hold the mutex
/// across an unrelated operation. Undo history is per active library: switching
/// clears it rather than applying one library's changeset to another.
#[derive(Default)]
pub struct LibraryService {
    inner: Mutex<OpenLibraries>,
    undo: Mutex<Vec<Vec<u8>>>,
    redo: Mutex<Vec<Vec<u8>>>,
}

fn history_lock<'a>(
    entries: &'a Mutex<Vec<Vec<u8>>>,
) -> Result<std::sync::MutexGuard<'a, Vec<Vec<u8>>>, LibraryError> {
    entries.lock().map_err(|_| LibraryError::Poisoned)
}

impl LibraryService {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&self, path: &Path) -> Result<i64, LibraryError> {
        self.open_with_mode(path, false)
    }

    /// Open a library with an explicit mode. `read_only` is SQLite's own
    /// read-only flag, so the service does not need to trust callers.
    pub fn open_with_mode(&self, path: &Path, read_only: bool) -> Result<i64, LibraryError> {
        let library = if read_only {
            Library::open_read_only(path)?
        } else {
            Library::open(path)?
        };
        let count = library.book_count()?;
        let key = library_key(path);
        {
            let mut guard = self.lock()?;
            guard.active = Some(key.clone());
            guard.libraries.insert(key, library);
        }
        self.reset_history()?;
        record_recent(path);
        Ok(count)
    }

    fn reset_history(&self) -> Result<(), LibraryError> {
        history_lock(&self.undo)?.clear();
        history_lock(&self.redo)?.clear();
        Ok(())
    }

    /// Open an existing library read-only. Kept as a named method so callers
    /// that want read-only do not pass a boolean they could invert.
    pub fn open_read_only(&self, path: &Path) -> Result<i64, LibraryError> {
        self.open_with_mode(path, true)
    }

    pub fn create(&self, path: &Path) -> Result<i64, LibraryError> {
        let library = Library::create(path)?;
        let count = library.book_count()?;
        let key = library_key(path);
        {
            let mut guard = self.lock()?;
            guard.active = Some(key.clone());
            guard.libraries.insert(key, library);
        }
        self.reset_history()?;
        record_recent(path);
        Ok(count)
    }

    /// Switch to a library that is already open. Returns its book count.
    pub fn switch(&self, path: &Path) -> Result<i64, LibraryError> {
        let key = library_key(path);
        let count = {
            let mut guard = self.lock()?;
            let count = guard
                .libraries
                .get(&key)
                .ok_or_else(|| {
                    LibraryError::Unsupported(format!(
                        "{} is not open; open it first",
                        path.display()
                    ))
                })?
                .book_count()?;
            guard.active = Some(key);
            count
        };
        self.reset_history()?;
        record_recent(path);
        Ok(count)
    }

    /// Every open library, with the active one first.
    pub fn open_paths(&self) -> Result<Vec<String>, LibraryError> {
        let guard = self.lock()?;
        let mut paths: Vec<String> = guard
            .libraries
            .keys()
            .map(|path| path.display().to_string())
            .collect();
        paths.sort();
        if let Some(active) = &guard.active {
            let active = active.display().to_string();
            paths.retain(|path| path != &active);
            paths.insert(0, active);
        }
        Ok(paths)
    }

    /// Close the active library and forget its open connection. Returns
    /// whether one was open; the remaining libraries stay open but inactive.
    pub fn close(&self) -> Result<bool, LibraryError> {
        let closed = {
            let mut guard = self.lock()?;
            match guard.active.take() {
                Some(path) => {
                    guard.libraries.remove(&path);
                    true
                }
                None => false,
            }
        };
        self.reset_history()?;
        Ok(closed)
    }

    pub fn path(&self) -> Result<Option<String>, LibraryError> {
        let guard = self.lock()?;
        Ok(guard.active.as_ref().map(|path| path.display().to_string()))
    }

    /// The open library's mode. No library is an error, as for every other
    /// accessor: "no library is open" is not the same as "read-write".
    pub fn is_read_only(&self) -> Result<bool, LibraryError> {
        let guard = self.lock()?;
        Ok(guard.active()?.is_read_only())
    }

    pub fn with_library<T>(
        &self,
        f: impl FnOnce(&Library) -> lorebook_calibre::Result<T>,
    ) -> Result<T, LibraryError> {
        let guard = self.lock()?;
        let library = guard.active()?;
        // Every command runs under a SQLite session. The changeset is empty
        // for reads and non-empty for writes, so "can be undone" is decided by
        // what wrote, not by a hand-maintained list of command names.
        let mut session = rusqlite::session::Session::new(library.conn()).map_err(|e| {
            LibraryError::Calibre(lorebook_calibre::CalibreError::Sql(format!(
                "history session: {e}"
            )))
        })?;
        session.attach(None).map_err(|e| {
            LibraryError::Calibre(lorebook_calibre::CalibreError::Sql(format!(
                "history attach: {e}"
            )))
        })?;
        let result = f(library).map_err(LibraryError::Calibre);
        let mut changes = Vec::new();
        if session.changeset_strm(&mut changes).is_ok() && !changes.is_empty() && result.is_ok() {
            history_lock(&self.undo)?.push(changes);
            history_lock(&self.redo)?.clear();
        }
        result
    }

    /// Undo the last write. Returns false when there is nothing to undo.
    pub fn undo(&self) -> Result<bool, LibraryError> {
        self.apply_history(true)
    }

    /// Redo the last undone write.
    pub fn redo(&self) -> Result<bool, LibraryError> {
        self.apply_history(false)
    }

    fn apply_history(&self, undo: bool) -> Result<bool, LibraryError> {
        let guard = self.lock()?;
        let library = guard.active()?;
        if library.is_read_only() {
            return Err(LibraryError::ReadOnly);
        }
        let (source, destination) = if undo {
            (&self.undo, &self.redo)
        } else {
            (&self.redo, &self.undo)
        };
        let Some(bytes) = history_lock(source)?.pop() else {
            return Ok(false);
        };
        let applied = if undo {
            let mut input = std::io::Cursor::new(bytes.as_slice());
            let mut inverted = Vec::new();
            rusqlite::session::invert_strm(&mut input, &mut inverted).map_err(|e| {
                LibraryError::Calibre(lorebook_calibre::CalibreError::Sql(format!(
                    "history invert: {e}"
                )))
            })?;
            inverted
        } else {
            bytes.clone()
        };
        let mut input = std::io::Cursor::new(applied);
        library
            .conn()
            .apply_strm(&mut input, None::<fn(&str) -> bool>, |_conflict, _item| {
                rusqlite::session::ConflictAction::SQLITE_CHANGESET_ABORT
            })
            .map_err(|e| {
                LibraryError::Calibre(lorebook_calibre::CalibreError::Sql(format!(
                    "history apply: {e}"
                )))
            })?;
        history_lock(destination)?.push(bytes);
        Ok(true)
    }

    pub fn history_depth(&self) -> Result<(usize, usize), LibraryError> {
        Ok((
            history_lock(&self.undo)?.len(),
            history_lock(&self.redo)?.len(),
        ))
    }

    /// Parse the built-in column display templates from the merged profile.
    /// A malformed template is a visible profile error, not an empty cell.
    fn display_templates(&self) -> Result<BTreeMap<String, Template>, LibraryError> {
        let profile = self.profile()?;
        let mut templates = BTreeMap::new();
        for (column, source) in &profile.ui.column_templates {
            let template = Template::parse_program(source)
                .map_err(|e| LibraryError::Profile(format!("column template {column}: {e}")))?;
            templates.insert(column.clone(), template);
        }
        Ok(templates)
    }

    pub fn list_page(&self, limit: i64, offset: i64) -> Result<BookPage, LibraryError> {
        let templates = self.display_templates()?;
        self.with_library(|library| {
            let books = lorebook_calibre::list_books_page(library.conn(), limit, offset)?;
            let total = lorebook_calibre::count_books(library.conn())?;
            Ok(BookPage {
                books: books
                    .iter()
                    .map(|book| BookDto::from(book).with_display(&templates))
                    .collect(),
                total,
                offset: offset.max(0),
                limit: limit.clamp(1, PAGE_MAX_LIMIT),
            })
        })
    }

    pub fn search(&self, query: &str, limit: i64, offset: i64) -> Result<BookPage, LibraryError> {
        let templates = self.display_templates()?;
        self.with_library(|library| {
            let page = lorebook_calibre::search_books(library.conn(), query, limit, offset)?;
            Ok(BookPage {
                books: page
                    .books
                    .iter()
                    .map(|book| BookDto::from(book).with_display(&templates))
                    .collect(),
                total: page.total,
                offset: offset.max(0),
                limit: limit.clamp(1, PAGE_MAX_LIMIT),
            })
        })
    }

    pub fn saved_searches(&self) -> Result<Vec<lorebook_calibre::SavedSearch>, LibraryError> {
        self.with_library(|library| lorebook_calibre::list_saved_searches(library.conn()))
    }

    pub fn save_search(
        &self,
        name: &str,
        query: &str,
    ) -> Result<lorebook_calibre::SavedSearch, LibraryError> {
        self.with_library(|library| lorebook_calibre::save_search(library.conn(), name, query))
    }

    pub fn fts_status(&self) -> Result<lorebook_calibre::FtsStatus, LibraryError> {
        self.with_library(|library| lorebook_calibre::fts::status(library.conn()))
    }

    pub fn fts_reindex(&self) -> Result<i64, LibraryError> {
        self.with_library(|library| lorebook_calibre::fts::rebuild(library.conn()))
    }

    pub fn fts_search(
        &self,
        query: &str,
        limit: i64,
        offset: i64,
    ) -> Result<lorebook_calibre::FtsPage, LibraryError> {
        self.with_library(|library| {
            lorebook_calibre::fts::search(library.conn(), query, limit, offset)
        })
    }

    /// Extract one book's readable text and replace its entry in the text
    /// index. The extraction runs outside the library lock; only the write
    /// takes it.
    pub fn index_text(&self, book: i64) -> Result<i64, LibraryError> {
        let path = self.with_library(|library| {
            let sources = lorebook_calibre::list_sources(library.conn(), book)?;
            sources
                .iter()
                .find(|source| {
                    source.state.is_usable()
                        && matches!(
                            source.format.to_ascii_uppercase().as_str(),
                            "EPUB" | "PDF" | "TXT"
                        )
                })
                .map(|source| Path::new(&source.path).to_path_buf())
                .ok_or_else(|| {
                    lorebook_calibre::CalibreError::Invalid(format!(
                        "book {book} has no EPUB, PDF or TXT source"
                    ))
                })
        })?;
        let text = lorebook_extract::book_text(&path)
            .map_err(|e| LibraryError::Unsupported(e.to_string()))?;
        self.with_library(|library| lorebook_calibre::fts::index_text(library.conn(), book, &text))
    }

    /// Index every book with a readable source. Errors are collected per book
    /// so one bad file does not abort the sweep.
    pub fn index_all_text(&self) -> Result<(i64, Vec<Value>), LibraryError> {
        self.index_all_text_with(|_, _| {})
    }

    /// The sweep with a progress callback; `done` is the number already
    /// attempted and `total` is fixed before the first book.
    pub fn index_all_text_with<F>(&self, mut progress: F) -> Result<(i64, Vec<Value>), LibraryError>
    where
        F: FnMut(i64, i64),
    {
        let ids: Vec<i64> = self.with_library(|library| {
            let mut stmt = library.conn().prepare(
                "SELECT DISTINCT book FROM book_sources
                 WHERE state = 'ok' AND lower(format) IN ('epub', 'pdf', 'txt')
                 ORDER BY book",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<std::result::Result<Vec<i64>, _>>()?)
        })?;
        let total = ids.len() as i64;
        let mut indexed = 0;
        let mut failed = Vec::new();
        for (done, id) in ids.into_iter().enumerate() {
            progress(done as i64, total);
            match self.index_text(id) {
                Ok(_) => indexed += 1,
                Err(error) => failed.push(json!({"book": id, "error": error.to_string()})),
            }
        }
        progress(total, total);
        Ok((indexed, failed))
    }

    pub fn save_view(&self, view: &lorebook_profile::View) -> Result<(), LibraryError> {
        let path = self.path()?.ok_or(LibraryError::NoLibrary)?;
        lorebook_profile::save_view(
            &lorebook_profile::library_profile_path(Path::new(&path)),
            view,
        )
        .map_err(|e| LibraryError::Calibre(lorebook_calibre::CalibreError::Invalid(e.to_string())))
    }

    pub fn reorder_views(&self, names: &[String]) -> Result<(), LibraryError> {
        let path = self.path()?.ok_or(LibraryError::NoLibrary)?;
        lorebook_profile::reorder_views(
            &lorebook_profile::library_profile_path(Path::new(&path)),
            names,
        )
        .map_err(|e| LibraryError::Calibre(lorebook_calibre::CalibreError::Invalid(e.to_string())))
    }

    pub fn reading_states(
        &self,
        book_ids: &[i64],
        device: &str,
    ) -> Result<Vec<lorebook_calibre::ReadingState>, LibraryError> {
        self.with_library(|library| {
            lorebook_calibre::list_reading_states(library.conn(), book_ids, device)
        })
    }

    pub fn text_status(&self) -> Result<lorebook_calibre::fts::TextStatus, LibraryError> {
        self.with_library(|library| lorebook_calibre::fts::text_status(library.conn()))
    }

    pub fn text_search(
        &self,
        query: &str,
        limit: i64,
        offset: i64,
    ) -> Result<lorebook_calibre::fts::TextPage, LibraryError> {
        self.with_library(|library| {
            lorebook_calibre::fts::search_text(library.conn(), query, limit, offset)
        })
    }

    pub fn facets(&self, facet: &str) -> Result<Vec<lorebook_calibre::FacetCount>, LibraryError> {
        self.with_library(|library| lorebook_calibre::facet_counts(library.conn(), facet))
    }

    pub fn virtual_libraries(&self) -> Result<Vec<lorebook_calibre::VirtualLibrary>, LibraryError> {
        self.with_library(|library| lorebook_calibre::virtual_libraries(library.conn()))
    }

    pub fn delete_search(&self, name: &str) -> Result<bool, LibraryError> {
        self.with_library(|library| lorebook_calibre::delete_saved_search(library.conn(), name))
    }

    pub fn get(&self, id: i64) -> Result<Option<BookDto>, LibraryError> {
        let templates = self.display_templates()?;
        self.with_library(|library| {
            let book = lorebook_calibre::get_book(library.conn(), id)?;
            let Some(book) = book else {
                return Ok(None);
            };
            let meta = lorebook_calibre::get_book_metadata(library.conn(), id)?;
            Ok(Some(
                BookDto::from_parts(&book, meta.as_ref()).with_display(&templates),
            ))
        })
    }

    /// Apply a metadata edit and return the book as it now reads.
    ///
    /// Read-only is refused before any SQL runs, so the UI gets a product
    /// message rather than SQLite's "attempt to write a readonly database".
    pub fn update(
        &self,
        id: i64,
        edit: &lorebook_calibre::BookEdit,
    ) -> Result<BookDto, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| {
            lorebook_calibre::update_book_metadata(library.conn(), id, edit)
        })?;
        self.get(id)?.ok_or(LibraryError::NoBook(id))
    }

    /// Apply tag/publisher/series/language changes to many books at once.
    pub fn bulk_update(
        &self,
        books: &[i64],
        edit: &lorebook_calibre::BulkEdit,
    ) -> Result<usize, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| {
            lorebook_calibre::bulk_update_metadata(library.conn(), books, edit)
        })
    }

    /// Move books into the library trash and drop their Calibre rows.
    pub fn trash(&self, books: &[i64]) -> Result<usize, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        let root = {
            let guard = self.lock()?;
            guard.active()?.path().to_path_buf()
        };
        self.with_library(|library| lorebook_calibre::trash_books(library.conn(), &root, books))
    }

    /// List what is in the library trash, newest first.
    pub fn trash_list(&self) -> Result<Vec<lorebook_calibre::TrashEntry>, LibraryError> {
        self.with_library(|library| lorebook_calibre::list_trash(library.conn()))
    }

    /// Restore trashed books to new rows and move their files back.
    pub fn restore(&self, trash: &[i64]) -> Result<Vec<i64>, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        let root = {
            let guard = self.lock()?;
            guard.active()?.path().to_path_buf()
        };
        self.with_library(|library| lorebook_calibre::restore_books(library.conn(), &root, trash))
    }

    /// Custom columns, in `custom_columns` order.
    pub fn columns(&self) -> Result<Vec<lorebook_calibre::CustomColumn>, LibraryError> {
        self.with_library(|library| lorebook_calibre::list_custom_columns(library.conn()))
    }

    /// Create a Calibre custom column. Composite columns take a template and
    /// have no value table; every other datatype creates its tables.
    pub fn create_column(
        &self,
        label: &str,
        name: &str,
        datatype: &str,
        multiple: bool,
        enum_values: &[String],
        template: Option<&str>,
    ) -> Result<i64, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| {
            if datatype.eq_ignore_ascii_case("composite") {
                let template = template.ok_or_else(|| {
                    lorebook_calibre::CalibreError::Invalid(
                        "composite columns need a template".into(),
                    )
                })?;
                lorebook_calibre::create_composite_column(library.conn(), label, name, template)
            } else {
                lorebook_calibre::create_custom_column(
                    library.conn(),
                    label,
                    name,
                    datatype,
                    multiple,
                    enum_values,
                )
            }
        })
    }

    pub fn chapters(&self, book: i64) -> Result<Vec<lorebook_extract::Chapter>, LibraryError> {
        let sources =
            self.with_library(|library| lorebook_calibre::list_sources(library.conn(), book))?;
        if let Some(source) = sources
            .iter()
            .find(|source| source.format.eq_ignore_ascii_case("epub") && source.state.is_usable())
        {
            return lorebook_extract::reader_chapters(Path::new(&source.path))
                .map_err(|e| LibraryError::Unsupported(e.to_string()));
        }

        // Calibre's converter is the reference implementation for AZW3/MOBI.
        // Use it to produce a temporary EPUB for the reader instead of writing
        // a second, worse PalmDB chapter parser. The temp file is deleted when
        // `chapters_from_conversion` returns.
        let source = sources
            .iter()
            .find(|source| {
                (source.format.eq_ignore_ascii_case("mobi")
                    || source.format.eq_ignore_ascii_case("azw3"))
                    && source.state.is_usable()
            })
            .ok_or_else(|| {
                LibraryError::Unsupported("book has no readable EPUB, MOBI or AZW3".into())
            })?;
        chapters_from_conversion(Path::new(&source.path))
    }

    pub fn reading_state(
        &self,
        book: i64,
        format: &str,
        device: &str,
    ) -> Result<Option<lorebook_calibre::ReadingState>, LibraryError> {
        self.with_library(|library| {
            lorebook_calibre::get_reading_state(library.conn(), book, format, device)
        })
    }

    pub fn set_reading_state(
        &self,
        book: i64,
        format: &str,
        device: &str,
        cfi: &str,
        pos_frac: f64,
    ) -> Result<lorebook_calibre::ReadingState, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| {
            lorebook_calibre::set_reading_state(library.conn(), book, format, device, cfi, pos_frac)
        })
    }

    pub fn profile(&self) -> Result<lorebook_profile::Profile, LibraryError> {
        let path = self.path()?.ok_or(LibraryError::NoLibrary)?;
        lorebook_profile::load_for(Path::new(&path))
            .map_err(|e| LibraryError::Profile(e.to_string()))
    }

    pub fn export_profile(&self, path: &Path) -> Result<(), LibraryError> {
        let profile = self.profile()?;
        lorebook_profile::export(&profile, path).map_err(|e| LibraryError::Profile(e.to_string()))
    }

    pub fn arrange_columns(
        &self,
        columns: &[lorebook_calibre::ColumnLayout],
    ) -> Result<(), LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| lorebook_calibre::arrange_columns(library.conn(), columns))
    }

    pub fn rename_column(&self, label: &str, name: &str) -> Result<(), LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| {
            lorebook_calibre::rename_custom_column(library.conn(), label, name)
        })
    }

    pub fn set_composite_template(
        &self,
        label: &str,
        template: &str,
    ) -> Result<bool, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| {
            lorebook_calibre::set_composite_template(library.conn(), label, template)
        })
    }

    pub fn set_column_format(
        &self,
        label: &str,
        date_format: Option<&str>,
        number_format: Option<&str>,
    ) -> Result<bool, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| {
            lorebook_calibre::set_column_format(library.conn(), label, date_format, number_format)
        })
    }

    pub fn delete_column(&self, label: &str) -> Result<bool, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| lorebook_calibre::delete_custom_column(library.conn(), label))
    }

    pub fn custom_values(
        &self,
        book: i64,
    ) -> Result<serde_json::Map<String, serde_json::Value>, LibraryError> {
        self.with_library(|library| lorebook_calibre::custom_values(library.conn(), book))
    }

    pub fn custom_values_page(
        &self,
        books: &[i64],
    ) -> Result<serde_json::Map<String, serde_json::Value>, LibraryError> {
        self.with_library(|library| {
            let mut out = serde_json::Map::new();
            for book in books {
                out.insert(
                    book.to_string(),
                    serde_json::Value::Object(lorebook_calibre::custom_values(
                        library.conn(),
                        *book,
                    )?),
                );
            }
            Ok(out)
        })
    }

    pub fn set_custom_value(
        &self,
        book: i64,
        label: &str,
        value: &serde_json::Value,
    ) -> Result<(), LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        self.with_library(|library| {
            lorebook_calibre::set_custom_value(library.conn(), book, label, value)
        })
    }

    /// Diff two books before merging; no writes.
    pub fn merge_preview(
        &self,
        keeper: i64,
        loser: i64,
    ) -> Result<lorebook_calibre::MergePreview, LibraryError> {
        self.with_library(|library| lorebook_calibre::merge_preview(library.conn(), keeper, loser))
    }

    /// Merge one book into another. Formats must be disjoint.
    pub fn merge(&self, keeper: i64, loser: i64) -> Result<(BookDto, Vec<String>), LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        let root = {
            let guard = self.lock()?;
            guard.active()?.path().to_path_buf()
        };
        let warnings = self.with_library(|library| {
            lorebook_calibre::merge_books(library.conn(), &root, keeper, loser)
        })?;
        let book = self.get(keeper)?.ok_or(LibraryError::NoBook(keeper))?;
        Ok((book, warnings))
    }

    /// Replace a book's cover with an image file. The file is copied; the
    /// original is never moved.
    pub fn set_cover(&self, book: i64, image: &Path) -> Result<BookDto, LibraryError> {
        if self.is_read_only()? {
            return Err(LibraryError::ReadOnly);
        }
        let root = {
            let guard = self.lock()?;
            guard.active()?.path().to_path_buf()
        };
        self.with_library(|library| {
            lorebook_calibre::set_cover(library.conn(), &root, book, image)
        })?;
        self.get(book)?.ok_or(LibraryError::NoBook(book))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, OpenLibraries>, LibraryError> {
        self.inner.lock().map_err(|_| LibraryError::Poisoned)
    }
}

/// A book as the frontend receives it. Kept in the plugin, not in the Tauri
/// shell: a CLI or a server consuming the same command gets the same shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookDto {
    pub id: i64,
    pub title: String,
    pub sort: Option<String>,
    pub author_sort: Option<String>,
    pub timestamp_ms: Option<i64>,
    pub pubdate_ms: Option<i64>,
    pub series_index: f64,
    pub has_cover: bool,
    pub authors: Vec<String>,
    pub tags: Vec<String>,
    pub series: Option<String>,
    pub formats: Vec<String>,
    /// Extended fields; populated by `library.get`, empty in a list page.
    pub publisher: Option<String>,
    pub languages: Vec<String>,
    pub identifiers: Vec<lorebook_calibre::MetadataIdentifier>,
    pub comments: Option<String>,
    pub last_modified: Option<String>,
    /// Rendered built-in column templates, keyed by column name. Empty when
    /// the profile defines no templates.
    #[serde(default)]
    pub display: BTreeMap<String, String>,
}

fn ms(t: Option<std::time::SystemTime>) -> Option<i64> {
    t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
}

impl BookDto {
    fn from_parts(b: &Book, meta: Option<&lorebook_calibre::BookMetadata>) -> Self {
        Self {
            id: b.id,
            title: b.title.clone(),
            sort: b.sort.clone(),
            author_sort: b.author_sort.clone(),
            timestamp_ms: ms(b.timestamp),
            pubdate_ms: ms(b.pubdate),
            series_index: b.series_index,
            has_cover: b.has_cover,
            authors: b.authors.clone(),
            tags: b.tags.clone(),
            series: b.series.clone(),
            formats: b.sources.iter().map(|s| s.format.clone()).collect(),
            publisher: meta.and_then(|m| m.publisher.clone()),
            languages: meta.map(|m| m.languages.clone()).unwrap_or_default(),
            identifiers: meta.map(|m| m.identifiers.clone()).unwrap_or_default(),
            comments: meta.and_then(|m| m.comments.clone()),
            last_modified: meta.and_then(|m| m.last_modified.clone()),
            display: BTreeMap::new(),
        }
    }

    fn with_display(mut self, templates: &BTreeMap<String, Template>) -> Self {
        if templates.is_empty() {
            return self;
        }
        let mut context = HashMap::new();
        context.insert("title".into(), self.title.clone());
        context.insert("sort".into(), self.sort.clone().unwrap_or_default());
        context.insert(
            "author_sort".into(),
            self.author_sort.clone().unwrap_or_default(),
        );
        context.insert("authors".into(), self.authors.join(" & "));
        context.insert("tags".into(), self.tags.join(","));
        context.insert("series".into(), self.series.clone().unwrap_or_default());
        context.insert(
            "series_index".into(),
            if self.series_index == 0.0 {
                String::new()
            } else {
                self.series_index.to_string()
            },
        );
        context.insert("formats".into(), self.formats.join(","));
        context.insert(
            "publisher".into(),
            self.publisher.clone().unwrap_or_default(),
        );
        context.insert("languages".into(), self.languages.join(","));
        context.insert(
            "identifiers".into(),
            self.identifiers
                .iter()
                .map(|identifier| format!("{}:{}", identifier.scheme, identifier.value))
                .collect::<Vec<_>>()
                .join(","),
        );
        context.insert("comments".into(), self.comments.clone().unwrap_or_default());
        context.insert(
            "timestamp".into(),
            self.timestamp_ms.map(|v| v.to_string()).unwrap_or_default(),
        );
        context.insert(
            "pubdate".into(),
            self.pubdate_ms.map(|v| v.to_string()).unwrap_or_default(),
        );
        self.display = templates
            .iter()
            .map(|(column, template)| (column.clone(), template.render(&context)))
            .collect();
        self
    }
}

impl From<&Book> for BookDto {
    fn from(b: &Book) -> Self {
        Self::from_parts(b, None)
    }
}

/// One page of books plus the total, so the consumer can show a page count
/// without a second round trip.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookPage {
    pub books: Vec<BookDto>,
    pub total: i64,
    pub offset: i64,
    pub limit: i64,
}

/// The plugin. It depends on the core's `commands` and `events`; it provides
/// `library`.
#[derive(Debug, Default, Clone)]
pub struct LibraryPlugin {
    providers_json: Option<String>,
}

impl LibraryPlugin {
    /// Load the library plugin with a provider registry supplied as JSON.
    pub fn with_providers_json(json: impl Into<String>) -> Self {
        Self {
            providers_json: Some(json.into()),
        }
    }
}

impl Plugin for LibraryPlugin {
    fn name(&self) -> &'static str {
        "lorebook.library"
    }

    fn dependencies(&self) -> &'static [ServiceName] {
        &["commands", "events"]
    }

    fn provides(&self) -> &'static [ServiceName] {
        &["library", "metadata"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        ctx.provide("library", LibraryService::new())?;
        ctx.provide(
            "metadata",
            MetadataService::new(self.providers_json.as_deref()).map_err(|e| {
                KernelError::PluginFailed {
                    plugin: "lorebook.library",
                    message: format!("metadata registry: {e}"),
                }
            })?,
        )?;
        let library = ctx.require::<LibraryService>("library")?;
        let metadata = ctx.require::<MetadataService>("metadata")?;
        let events = ctx.require::<EventBus>("events")?;
        let command_registry = ctx.require::<CommandRegistry>("commands")?;

        register(
            ctx,
            CommandSpec::new("chain.run", "Run a sequence of commands in order")
                .arg("steps", true)
                .arg("context", false),
            {
                let commands = command_registry.clone();
                move |invocation| {
                    let value = invocation
                        .args
                        .get("steps")
                        .ok_or_else(|| CommandError::InvalidArgs("steps is required".into()))?;
                    let steps = parse_steps(value)?;
                    let context = chain_context(&invocation);
                    run_steps(&commands, &steps, &context)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("chain.save", "Save a named command chain")
                .arg("name", true)
                .arg("steps", true),
            {
                let library = library.clone();
                let commands = command_registry.clone();
                move |invocation| {
                    let name = arg_string(&invocation, "name")?;
                    if name.trim().is_empty() {
                        return Err(CommandError::InvalidArgs("name is empty".into()));
                    }
                    let value = invocation
                        .args
                        .get("steps")
                        .ok_or_else(|| CommandError::InvalidArgs("steps is required".into()))?;
                    let steps = parse_steps(value)?;
                    for step in &steps {
                        if !commands.list().iter().any(|info| info.name == step.command) {
                            return Err(CommandError::InvalidArgs(format!(
                                "unknown command {}",
                                step.command
                            )));
                        }
                    }
                    let json = serde_json::to_string(&steps)
                        .map_err(|e| CommandError::Handler(format!("steps: {e}")))?;
                    library
                        .with_library(|opened| {
                            lorebook_calibre::save_chain(opened.conn(), &name, &json)
                        })
                        .map_err(command_error)?;
                    Ok(Value::Null)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("chain.list", "List saved command chains"),
            {
                let library = library.clone();
                move |_invocation| {
                    let chains = library
                        .with_library(|opened| lorebook_calibre::list_chains(opened.conn()))
                        .map_err(command_error)?;
                    serde_json::to_value(chains)
                        .map_err(|e| CommandError::Handler(format!("chains: {e}")))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("chain.delete", "Delete a saved command chain").arg("name", true),
            {
                let library = library.clone();
                move |invocation| {
                    let name = arg_string(&invocation, "name")?;
                    let deleted = library
                        .with_library(|opened| lorebook_calibre::delete_chain(opened.conn(), &name))
                        .map_err(command_error)?;
                    Ok(Value::Bool(deleted))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("chain.run_saved", "Run a saved command chain")
                .arg("name", true)
                .arg("context", false),
            {
                let library = library.clone();
                let commands = command_registry.clone();
                move |invocation| {
                    let name = arg_string(&invocation, "name")?;
                    let steps = library
                        .with_library(|opened| lorebook_calibre::get_chain(opened.conn(), &name))
                        .map_err(command_error)?
                        .ok_or_else(|| {
                            CommandError::InvalidArgs(format!("no chain named {name:?}"))
                        })?;
                    let steps: Vec<ChainStep> = serde_json::from_str(&steps)
                        .map_err(|e| CommandError::Handler(format!("stored chain: {e}")))?;
                    let context = chain_context(&invocation);
                    run_steps(&commands, &steps, &context)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("history.undo", "Undo the last database write"),
            {
                let library = library.clone();
                move |_invocation| {
                    let undone = library.undo().map_err(command_error)?;
                    Ok(Value::Bool(undone))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("history.redo", "Redo the last undone write"),
            {
                let library = library.clone();
                move |_invocation| {
                    let redone = library.redo().map_err(command_error)?;
                    Ok(Value::Bool(redone))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("history.status", "Count undo and redo entries"),
            {
                let library = library.clone();
                move |_invocation| {
                    let (undo, redo) = library.history_depth().map_err(command_error)?;
                    Ok(json!({ "undo": undo, "redo": redo }))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("book.chapters", "Read an EPUB's spine documents").arg("book", true),
            {
                let library = library.clone();
                move |invocation| {
                    let book = arg_i64(&invocation, "book")?;
                    let chapters = library.chapters(book).map_err(command_error)?;
                    serde_json::to_value(chapters)
                        .map_err(|e| CommandError::Handler(format!("chapters: {e}")))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "reading.get",
                "Read the position for a book, format and device",
            )
            .arg("book", true)
            .arg("format", true)
            .arg("device", true),
            {
                let library = library.clone();
                move |invocation| {
                    let book = arg_i64(&invocation, "book")?;
                    let format = arg_string(&invocation, "format")?;
                    let device = arg_string(&invocation, "device")?;
                    let state = library
                        .reading_state(book, &format, &device)
                        .map_err(command_error)?;
                    serde_json::to_value(state)
                        .map_err(|e| CommandError::Handler(format!("reading state: {e}")))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "reading.set",
                "Record a position for a book, format and device",
            )
            .arg("book", true)
            .arg("format", true)
            .arg("device", true)
            .arg("cfi", false)
            .arg("chapter", false)
            .arg("posFrac", true),
            {
                let library = library.clone();
                move |invocation| {
                    let book = arg_i64(&invocation, "book")?;
                    let format = arg_string(&invocation, "format")?;
                    let device = arg_string(&invocation, "device")?;
                    let chapter = invocation
                        .args
                        .get("chapter")
                        .and_then(Value::as_u64)
                        .map(|chapter| chapter as usize);
                    let cfi = invocation
                        .args
                        .get("cfi")
                        .and_then(Value::as_str)
                        .filter(|cfi| !cfi.is_empty())
                        .map(str::to_string)
                        .or_else(|| chapter.map(lorebook_calibre::chapter_cfi))
                        .unwrap_or_default();
                    let pos_frac = invocation
                        .args
                        .get("posFrac")
                        .and_then(Value::as_f64)
                        .ok_or_else(|| {
                            CommandError::InvalidArgs("posFrac must be a number".into())
                        })?;
                    let state = library
                        .set_reading_state(book, &format, &device, &cfi, pos_frac)
                        .map_err(command_error)?;
                    serde_json::to_value(state)
                        .map_err(|e| CommandError::Handler(format!("reading state: {e}")))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "reading.list",
                "Latest reading position per book for one device",
            )
            .arg("book_ids", true)
            .arg("device", true),
            {
                let library = library.clone();
                move |invocation| {
                    let ids = invocation
                        .args
                        .get("book_ids")
                        .and_then(Value::as_array)
                        .ok_or_else(|| {
                            CommandError::InvalidArgs("book_ids must be an array".into())
                        })?;
                    if ids.len() > PAGE_MAX_LIMIT as usize {
                        return Err(CommandError::InvalidArgs(format!(
                            "book_ids is limited to {PAGE_MAX_LIMIT} entries"
                        )));
                    }
                    let ids = ids
                        .iter()
                        .map(|id| {
                            id.as_i64().ok_or_else(|| {
                                CommandError::InvalidArgs("book_ids must contain integers".into())
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let device = arg_string(&invocation, "device")?;
                    let states = library
                        .reading_states(&ids, &device)
                        .map_err(command_error)?;
                    serde_json::to_value(states)
                        .map_err(|e| CommandError::Handler(format!("reading list: {e}")))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("profile.save_view", "Create or replace a profile view")
                .arg("name", true)
                .arg("query", false)
                .arg("columns", false)
                .arg("sort", false)
                .arg("groupBy", false),
            {
                let library = library.clone();
                move |invocation| {
                    let name = arg_string(&invocation, "name")?;
                    let query = invocation
                        .args
                        .get("query")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let columns = invocation
                        .args
                        .get("columns")
                        .and_then(Value::as_array)
                        .map(|values| {
                            values
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let sort = invocation
                        .args
                        .get("sort")
                        .and_then(Value::as_str)
                        .filter(|value| !value.trim().is_empty())
                        .map(str::to_string);
                    let group_by = invocation
                        .args
                        .get("groupBy")
                        .and_then(Value::as_str)
                        .filter(|value| !value.trim().is_empty())
                        .map(str::to_string);
                    let view = lorebook_profile::View {
                        name,
                        query,
                        columns,
                        sort,
                        group_by,
                        extra: Default::default(),
                    };
                    library.save_view(&view).map_err(command_error)?;
                    Ok(Value::Null)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "profile.reorder_views",
                "Reorder saved views in the library profile",
            )
            .arg("names", true),
            {
                let library = library.clone();
                move |invocation| {
                    let names: Vec<String> = invocation
                        .args
                        .get("names")
                        .cloned()
                        .ok_or_else(|| CommandError::InvalidArgs("names is required".into()))
                        .and_then(|value| {
                            serde_json::from_value(value).map_err(|e| {
                                CommandError::InvalidArgs(format!("names must be strings: {e}"))
                            })
                        })?;
                    library.reorder_views(&names).map_err(command_error)?;
                    Ok(Value::Null)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("profile.load", "Load the merged global and library profile"),
            {
                let library = library.clone();
                move |_invocation| {
                    let profile = library.profile().map_err(command_error)?;
                    serde_json::to_value(profile)
                        .map_err(|e| CommandError::Handler(format!("profile: {e}")))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("profile.export", "Write the merged profile as TOML")
                .arg("path", true),
            {
                let library = library.clone();
                move |invocation| {
                    let path = arg_string(&invocation, "path")?;
                    library
                        .export_profile(Path::new(&path))
                        .map_err(command_error)?;
                    Ok(Value::Null)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.recent", "List recently opened libraries"),
            move |_invocation| Ok(json!({"libraries": recent_libraries()})),
        )?;

        register(
            ctx,
            CommandSpec::new(
                "metadata.providers",
                "List metadata providers and capabilities",
            ),
            {
                let metadata = metadata.clone();
                move |_invocation| Ok(json!({"providers": metadata.providers()}))
            },
        )?;

        register(
            ctx,
            CommandSpec::new("metadata.search", "Ask one provider for suggestions")
                .arg("provider", true)
                .arg("query", true),
            {
                let metadata = metadata.clone();
                move |invocation| {
                    let provider = arg_string(&invocation, "provider")?;
                    let query = arg_string(&invocation, "query")?;
                    let key = invocation
                        .args
                        .get("key")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    metadata
                        .search(&provider, &query, key.as_deref())
                        .map(|suggestions| json!({"suggestions": suggestions}))
                        .map_err(|e| CommandError::Handler(e.to_string()))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "metadata.apply",
                "Apply only the selected fields from a metadata suggestion",
            )
            .undoable()
            .permission("library.write")
            .arg("book", true)
            .arg("suggestion", true)
            .arg("fields", true),
            {
                let library = library.clone();
                move |invocation| {
                    let book = arg_i64(&invocation, "book")?;
                    let suggestion: lorebook_metadata::Suggestion = serde_json::from_value(
                        invocation.args.get("suggestion").cloned().ok_or_else(|| {
                            CommandError::InvalidArgs("`suggestion` is required".into())
                        })?,
                    )
                    .map_err(|e| CommandError::InvalidArgs(format!("`suggestion`: {e}")))?;
                    let fields: Vec<String> =
                        serde_json::from_value(invocation.args.get("fields").cloned().ok_or_else(
                            || CommandError::InvalidArgs("`fields` is required".into()),
                        )?)
                        .map_err(|e| CommandError::InvalidArgs(format!("`fields`: {e}")))?;
                    let current = library.get(book).map_err(command_error)?.ok_or_else(|| {
                        CommandError::Handler(format!("book {book} does not exist"))
                    })?;
                    let edit = suggestion_edit(&current, &suggestion, &fields)?;
                    library
                        .update(book, &edit)
                        .map(|book| json!(book))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "metadata.backfill",
                "Fill blank fields from a provider's first suggestion",
            )
            .arg("provider", true)
            .arg("books", true)
            .arg("apply", false),
            {
                let metadata = metadata.clone();
                let library = library.clone();
                move |invocation| {
                    let provider = arg_string(&invocation, "provider")?;
                    let books = invocation
                        .args
                        .get("books")
                        .and_then(Value::as_array)
                        .ok_or_else(|| {
                            CommandError::InvalidArgs("books must be an array".into())
                        })?;
                    let apply = invocation
                        .args
                        .get("apply")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let mut report = Vec::new();
                    for value in books {
                        let id = value.as_i64().ok_or_else(|| {
                            CommandError::InvalidArgs("books must contain integers".into())
                        })?;
                        let (book, current) = library
                            .with_library(|opened| {
                                let book = lorebook_calibre::get_book(opened.conn(), id)?
                                    .ok_or_else(|| {
                                        lorebook_calibre::CalibreError::Invalid(format!(
                                            "book {id} does not exist"
                                        ))
                                    })?;
                                let current =
                                    lorebook_calibre::get_book_metadata(opened.conn(), id)?
                                        .unwrap_or_default();
                                Ok((book, current))
                            })
                            .map_err(command_error)?;
                        let mut query = book.title.clone();
                        if let Some(author) = book.authors.first() {
                            query.push(' ');
                            query.push_str(author);
                        }
                        let suggestions = metadata
                            .search(&provider, &query, None)
                            .map_err(|e| CommandError::Handler(e.to_string()))?;
                        let Some(suggestion) = suggestions.first() else {
                            report.push(
                                json!({ "book": id, "applied": false, "reason": "no suggestion" }),
                            );
                            continue;
                        };
                        let edit = backfill_edit(&book, &current, suggestion);
                        let fields = edit_fields(&edit);
                        if apply && !fields.is_empty() {
                            library
                                .with_library(|opened| {
                                    lorebook_calibre::update_book_metadata(opened.conn(), id, &edit)
                                })
                                .map_err(command_error)?;
                        }
                        report.push(json!({
                            "book": id,
                            "applied": apply && !fields.is_empty(),
                            "fields": fields,
                            "suggestion": suggestion,
                        }));
                    }
                    Ok(json!({ "provider": provider, "books": report }))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.open", "Open an existing Calibre library")
                .arg("path", true)
                .arg("read_only", false),
            {
                let library = library.clone();
                let events = events.clone();
                move |invocation| {
                    let path = arg_string(&invocation, "path")?;
                    let read_only = invocation
                        .args
                        .get("read_only")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let count = library
                        .open_with_mode(Path::new(&path), read_only)
                        .map_err(command_error)?;
                    events.emit(
                        "library_opened",
                        json!({"path": path, "count": count, "readOnly": read_only}),
                    );
                    Ok(json!(count))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.switch", "Switch to an already-open library")
                .arg("path", true),
            {
                let library = library.clone();
                let events = events.clone();
                move |invocation| {
                    let path = arg_string(&invocation, "path")?;
                    let count = library.switch(Path::new(&path)).map_err(command_error)?;
                    events.emit("library_switched", json!({"path": path, "count": count}));
                    Ok(json!(count))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.open_list", "List every open library"),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .open_paths()
                        .map(|paths| json!({"paths": paths}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.create", "Create a library Calibre can open")
                .arg("path", true),
            {
                let library = library.clone();
                let events = events.clone();
                move |invocation| {
                    let path = arg_string(&invocation, "path")?;
                    let count = library.create(Path::new(&path)).map_err(command_error)?;
                    events.emit("library_created", json!({"path": path, "count": count}));
                    Ok(json!(count))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.close", "Close the open library"),
            {
                let library = library.clone();
                let events = events.clone();
                move |_invocation| {
                    let was_open = library.close().map_err(command_error)?;
                    if was_open {
                        events.emit("library_closed", json!({}));
                    }
                    Ok(Value::Null)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.path", "Path of the open library"),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .path()
                        .map(|path| json!(path))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.read_only", "Whether the open library is read-only"),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .is_read_only()
                        .map(|mode| json!(mode))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.list", "One page of books")
                .arg("limit", false)
                .arg("offset", false),
            {
                let library = library.clone();
                move |invocation| {
                    let limit = arg_i64_or(&invocation, "limit", 50)?;
                    let offset = arg_i64_or(&invocation, "offset", 0)?;
                    library
                        .list_page(limit, offset)
                        .map(|page| json!(page))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("book.search", "Search books with Calibre-style syntax")
                .arg("query", true)
                .arg("limit", false)
                .arg("offset", false),
            {
                let library = library.clone();
                move |invocation| {
                    let query = arg_string(&invocation, "query")?;
                    let limit = arg_i64_or(&invocation, "limit", 50)?;
                    let offset = arg_i64_or(&invocation, "offset", 0)?;
                    library
                        .search(&query, limit, offset)
                        .map(|page| json!(page))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("search.saved", "List saved searches"),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .saved_searches()
                        .map(|searches| json!({"searches": searches}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("search.save", "Save a validated search by name")
                .arg("name", true)
                .arg("query", true),
            {
                let library = library.clone();
                move |invocation| {
                    let name = arg_string(&invocation, "name")?;
                    let query = arg_string(&invocation, "query")?;
                    library
                        .save_search(&name, &query)
                        .map(|saved| json!(saved))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("search.delete", "Delete a saved search by name").arg("name", true),
            {
                let library = library.clone();
                move |invocation| {
                    let name = arg_string(&invocation, "name")?;
                    library
                        .delete_search(&name)
                        .map(|deleted| json!({"deleted": deleted}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("browse.facets", "Counts for the tag browser").arg("facet", true),
            {
                let library = library.clone();
                move |invocation| {
                    let facet = arg_string(&invocation, "facet")?;
                    library
                        .facets(&facet)
                        .map(|items| json!({"facet": facet, "items": items}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "library.virtuals",
                "Saved searches as virtual libraries with counts",
            ),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .virtual_libraries()
                        .map(|libraries| json!({"libraries": libraries}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("fts.status", "Whether the full-text index is current"),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .fts_status()
                        .map(|status| json!(status))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("fts.reindex", "Rebuild the metadata full-text index"),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .fts_reindex()
                        .map(|indexed| json!({"indexed": indexed}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("fts.text_status", "Whether the book-text index is current"),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .text_status()
                        .map(|status| json!(status))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "fts.index_text",
                "Extract one book's text into the FTS index",
            )
            .arg("book", true),
            {
                let library = library.clone();
                move |invocation| {
                    let book = arg_i64(&invocation, "book")?;
                    library
                        .index_text(book)
                        .map(|chars| json!({"book": book, "chars": chars}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "fts.index_all",
                "Extract every readable book into the text index",
            ),
            {
                let library = library.clone();
                let events = ctx.require::<EventBus>("events")?;
                move |_invocation| {
                    let (indexed, failed) = library
                        .index_all_text_with(|done, total| {
                            events
                                .emit("fts.index.progress", json!({"done": done, "total": total}));
                        })
                        .map_err(command_error)?;
                    Ok(json!({"indexed": indexed, "failed": failed}))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("fts.text_search", "Search book text with snippets")
                .arg("query", true)
                .arg("limit", false)
                .arg("offset", false),
            {
                let library = library.clone();
                move |invocation| {
                    let query = arg_string(&invocation, "query")?;
                    let limit = arg_i64_or(&invocation, "limit", 50)?;
                    let offset = arg_i64_or(&invocation, "offset", 0)?;
                    let page = library
                        .text_search(&query, limit, offset)
                        .map_err(command_error)?;
                    let hits: Vec<Value> = page
                        .hits
                        .iter()
                        .map(
                            |hit| json!({"book": BookDto::from(&hit.book), "snippet": hit.snippet}),
                        )
                        .collect();
                    Ok(json!({"hits": hits, "total": page.total}))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("fts.search", "FTS5 search with snippets")
                .arg("query", true)
                .arg("limit", false)
                .arg("offset", false),
            {
                let library = library.clone();
                move |invocation| {
                    let query = arg_string(&invocation, "query")?;
                    let limit = arg_i64_or(&invocation, "limit", 50)?;
                    let offset = arg_i64_or(&invocation, "offset", 0)?;
                    let page = library
                        .fts_search(&query, limit, offset)
                        .map_err(command_error)?;
                    let hits: Vec<Value> = page
                        .hits
                        .iter()
                        .map(
                            |hit| json!({"book": BookDto::from(&hit.book), "snippet": hit.snippet}),
                        )
                        .collect();
                    Ok(json!({"hits": hits, "total": page.total}))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.get", "One book in full").arg("id", true),
            {
                let library = library.clone();
                move |invocation| {
                    let id = arg_i64(&invocation, "id")?;
                    library
                        .get(id)
                        .map(|book| json!(book))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("book.update", "Edit a book's metadata")
                .undoable()
                .permission("library.write")
                .arg("id", true)
                .arg("edit", true),
            {
                let library = library.clone();
                move |invocation| {
                    let id = arg_i64(&invocation, "id")?;
                    let edit: lorebook_calibre::BookEdit =
                        serde_json::from_value(invocation.args.get("edit").cloned().ok_or_else(
                            || CommandError::InvalidArgs("`edit` is required".into()),
                        )?)
                        .map_err(|e| CommandError::InvalidArgs(format!("`edit`: {e}")))?;
                    library
                        .update(id, &edit)
                        .map(|book| json!(book))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("book.set_cover", "Replace a book's cover image")
                .undoable()
                .permission("library.write")
                .arg("book", true)
                .arg("path", true),
            {
                let library = library.clone();
                move |invocation| {
                    let book = arg_i64(&invocation, "book")?;
                    let path = arg_string(&invocation, "path")?;
                    library
                        .set_cover(book, Path::new(&path))
                        .map(|book| json!(book))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "book.bulk_update",
                "Edit tags, publisher, series or languages in bulk",
            )
            .undoable()
            .permission("library.write")
            .arg("books", true)
            .arg("edit", true),
            {
                let library = library.clone();
                move |invocation| {
                    let books: Vec<i64> =
                        serde_json::from_value(invocation.args.get("books").cloned().ok_or_else(
                            || CommandError::InvalidArgs("books is required".into()),
                        )?)
                        .map_err(|e| CommandError::InvalidArgs(format!("books: {e}")))?;
                    let edit: lorebook_calibre::BulkEdit =
                        serde_json::from_value(
                            invocation.args.get("edit").cloned().ok_or_else(|| {
                                CommandError::InvalidArgs("edit is required".into())
                            })?,
                        )
                        .map_err(|e| CommandError::InvalidArgs(format!("edit: {e}")))?;
                    library
                        .bulk_update(&books, &edit)
                        .map(|updated| json!({ "updated": updated }))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "library.custom_values_page",
                "Custom column values for a page of books",
            )
            .arg("books", true),
            {
                let library = library.clone();
                move |invocation| {
                    let books = invocation
                        .args
                        .get("books")
                        .and_then(Value::as_array)
                        .ok_or_else(|| {
                            CommandError::InvalidArgs("books must be an array".into())
                        })?;
                    if books.len() > PAGE_MAX_LIMIT as usize {
                        return Err(CommandError::InvalidArgs(format!(
                            "books is limited to {PAGE_MAX_LIMIT} entries"
                        )));
                    }
                    let books = books
                        .iter()
                        .map(|book| {
                            book.as_i64().ok_or_else(|| {
                                CommandError::InvalidArgs("books must contain integers".into())
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let values = library.custom_values_page(&books).map_err(command_error)?;
                    Ok(Value::Object(values))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("column.list", "List custom columns"),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .columns()
                        .map(|columns| json!({"columns": columns}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("column.create", "Create a Calibre custom column")
                .arg("label", true)
                .arg("name", true)
                .arg("datatype", true),
            {
                let library = library.clone();
                move |invocation| {
                    let label = arg_string(&invocation, "label")?;
                    let name = arg_string(&invocation, "name")?;
                    let datatype = arg_string(&invocation, "datatype")?;
                    let multiple = invocation
                        .args
                        .get("multiple")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    let enum_values: Vec<String> = invocation
                        .args
                        .get("enumValues")
                        .cloned()
                        .map(serde_json::from_value)
                        .transpose()
                        .map_err(|e| CommandError::InvalidArgs(format!("enumValues: {e}")))?
                        .unwrap_or_default();
                    let template = invocation
                        .args
                        .get("template")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string);
                    library
                        .create_column(
                            &label,
                            &name,
                            &datatype,
                            multiple,
                            &enum_values,
                            template.as_deref(),
                        )
                        .map(|id| json!({"id": id}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("column.arrange", "Order and hide custom columns")
                .arg("columns", true),
            {
                let library = library.clone();
                move |invocation| {
                    let columns: Vec<lorebook_calibre::ColumnLayout> = invocation
                        .args
                        .get("columns")
                        .cloned()
                        .ok_or_else(|| CommandError::InvalidArgs("columns is required".into()))
                        .and_then(|value| {
                            serde_json::from_value(value)
                                .map_err(|e| CommandError::InvalidArgs(format!("columns: {e}")))
                        })?;
                    library.arrange_columns(&columns).map_err(command_error)?;
                    Ok(Value::Null)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("column.rename", "Rename a custom column's display name")
                .arg("label", true)
                .arg("name", true),
            {
                let library = library.clone();
                move |invocation| {
                    let label = arg_string(&invocation, "label")?;
                    let name = arg_string(&invocation, "name")?;
                    library
                        .rename_column(&label, &name)
                        .map_err(command_error)?;
                    Ok(Value::Null)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "column.set_template",
                "Retune a composite column's template",
            )
            .arg("label", true)
            .arg("template", true),
            {
                let library = library.clone();
                move |invocation| {
                    let label = arg_string(&invocation, "label")?;
                    let template = arg_string(&invocation, "template")?;
                    library
                        .set_composite_template(&label, &template)
                        .map(|changed| json!({"changed": changed}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new(
                "column.set_format",
                "Set a column's date or number display format",
            )
            .arg("label", true)
            .arg("dateFormat", false)
            .arg("numberFormat", false),
            {
                let library = library.clone();
                move |invocation| {
                    let label = arg_string(&invocation, "label")?;
                    let date_format = invocation
                        .args
                        .get("dateFormat")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let number_format = invocation
                        .args
                        .get("numberFormat")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    library
                        .set_column_format(&label, date_format.as_deref(), number_format.as_deref())
                        .map(|changed| json!({"changed": changed}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("column.delete", "Mark a custom column for deletion")
                .arg("label", true),
            {
                let library = library.clone();
                move |invocation| {
                    let label = arg_string(&invocation, "label")?;
                    library
                        .delete_column(&label)
                        .map(|deleted| json!({"deleted": deleted}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("column.values", "Read a book's custom column values")
                .arg("book", true),
            {
                let library = library.clone();
                move |invocation| {
                    let book = arg_i64(&invocation, "book")?;
                    library
                        .custom_values(book)
                        .map(|values| json!({"values": values}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("column.set", "Set one custom column value")
                .arg("book", true)
                .arg("label", true)
                .arg("value", true),
            {
                let library = library.clone();
                move |invocation| {
                    let book = arg_i64(&invocation, "book")?;
                    let label = arg_string(&invocation, "label")?;
                    let value = invocation
                        .args
                        .get("value")
                        .cloned()
                        .ok_or_else(|| CommandError::InvalidArgs("value is required".into()))?;
                    library
                        .set_custom_value(book, &label, &value)
                        .map(|_| json!({"ok": true}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("book.merge_preview", "Diff two books before merging")
                .arg("keeper", true)
                .arg("loser", true),
            {
                let library = library.clone();
                move |invocation| {
                    let keeper = arg_i64(&invocation, "keeper")?;
                    let loser = arg_i64(&invocation, "loser")?;
                    library
                        .merge_preview(keeper, loser)
                        .map(|preview| json!(preview))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("book.merge", "Merge one book into another")
                .arg("keeper", true)
                .arg("loser", true),
            {
                let library = library.clone();
                move |invocation| {
                    let keeper = arg_i64(&invocation, "keeper")?;
                    let loser = arg_i64(&invocation, "loser")?;
                    library
                        .merge(keeper, loser)
                        .map(|(book, warnings)| json!({"book": book, "warnings": warnings}))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("book.trash", "Move books into the library trash").arg("books", true),
            {
                let library = library.clone();
                move |invocation| {
                    let books: Vec<i64> =
                        serde_json::from_value(invocation.args.get("books").cloned().ok_or_else(
                            || CommandError::InvalidArgs("books is required".into()),
                        )?)
                        .map_err(|e| CommandError::InvalidArgs(format!("books: {e}")))?;
                    library
                        .trash(&books)
                        .map(|trashed| json!({ "trashed": trashed }))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("book.restore", "Restore books from the library trash")
                .arg("trash", true),
            {
                let library = library.clone();
                move |invocation| {
                    let trash: Vec<i64> =
                        serde_json::from_value(invocation.args.get("trash").cloned().ok_or_else(
                            || CommandError::InvalidArgs("trash is required".into()),
                        )?)
                        .map_err(|e| CommandError::InvalidArgs(format!("trash: {e}")))?;
                    library
                        .restore(&trash)
                        .map(|books| json!({ "books": books }))
                        .map_err(command_error)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("library.trash", "List trashed books"),
            {
                let library = library.clone();
                move |_invocation| {
                    library
                        .trash_list()
                        .map(|entries| json!({ "entries": entries }))
                        .map_err(command_error)
                }
            },
        )?;

        Ok(())
    }
}

fn register<F>(ctx: &Context, spec: CommandSpec, handler: F) -> Result<(), KernelError>
where
    F: Fn(CommandInvocation) -> Result<Value, CommandError> + Send + Sync + 'static,
{
    let name = spec.name.clone();
    let commands = ctx.require::<CommandRegistry>("commands")?;
    commands.register(spec, handler)?;
    ctx.effect(move || {
        commands.unregister(&name);
    });
    Ok(())
}

fn command_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::Handler(error.to_string())
}

fn arg_string(invocation: &CommandInvocation, key: &str) -> Result<String, CommandError> {
    invocation
        .args
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| CommandError::InvalidArgs(format!("`{key}` must be a string")))
}

/// Build the edit for `metadata.apply`: unlike backfill, the user explicitly
/// selected these fields, so a selected field replaces the current value while
/// every other field is left alone. Tags merge (a suggestion rarely repeats the
/// user's own tags), and an ISBN replaces the old ISBN while preserving other
/// identifier schemes.
fn suggestion_edit(
    current: &BookDto,
    suggestion: &lorebook_metadata::Suggestion,
    fields: &[String],
) -> Result<lorebook_calibre::BookEdit, CommandError> {
    if fields.is_empty() {
        return Err(CommandError::InvalidArgs(
            "select at least one field to apply".into(),
        ));
    }
    let mut edit = lorebook_calibre::BookEdit::default();
    for field in fields {
        match field.as_str() {
            "title" => edit.title = Some(suggestion.title.clone()),
            "authors" => {
                if suggestion.authors.is_empty() {
                    return Err(CommandError::InvalidArgs(
                        "the suggestion has no authors".into(),
                    ));
                }
                edit.authors = Some(suggestion.authors.clone());
            }
            "tags" => {
                if suggestion.subjects.is_empty() {
                    return Err(CommandError::InvalidArgs(
                        "the suggestion has no subjects".into(),
                    ));
                }
                let mut tags = current.tags.clone();
                for subject in &suggestion.subjects {
                    if !tags.iter().any(|tag| tag.eq_ignore_ascii_case(subject)) {
                        tags.push(subject.clone());
                    }
                }
                edit.tags = Some(tags);
            }
            "language" => {
                let language = suggestion.language.as_ref().ok_or_else(|| {
                    CommandError::InvalidArgs("the suggestion has no language".into())
                })?;
                edit.languages = Some(vec![language.clone()]);
            }
            "isbn" => {
                let isbn = suggestion.isbn.as_ref().ok_or_else(|| {
                    CommandError::InvalidArgs("the suggestion has no ISBN".into())
                })?;
                let mut identifiers: Vec<lorebook_calibre::MetadataIdentifier> = current
                    .identifiers
                    .iter()
                    .filter(|identifier| !identifier.scheme.eq_ignore_ascii_case("isbn"))
                    .cloned()
                    .collect();
                identifiers.push(lorebook_calibre::MetadataIdentifier {
                    scheme: "isbn".into(),
                    value: isbn.clone(),
                });
                edit.identifiers = Some(identifiers);
            }
            other => {
                return Err(CommandError::InvalidArgs(format!(
                    "unknown field {other:?}; choose title, authors, tags, language or isbn"
                )));
            }
        }
    }
    edit.expected_modified = current.last_modified.clone();
    Ok(edit)
}

fn backfill_edit(
    book: &Book,
    current: &lorebook_calibre::BookMetadata,
    suggestion: &lorebook_metadata::Suggestion,
) -> lorebook_calibre::BookEdit {
    let mut edit = lorebook_calibre::BookEdit::default();
    if book.authors.is_empty() && !suggestion.authors.is_empty() {
        edit.authors = Some(suggestion.authors.clone());
    }
    if book.tags.is_empty() && !suggestion.subjects.is_empty() {
        edit.tags = Some(suggestion.subjects.clone());
    }
    edit.publisher = None;
    if current.languages.is_empty() {
        edit.languages = suggestion.language.clone().map(|language| vec![language]);
    }
    if let Some(isbn) = suggestion
        .isbn
        .as_ref()
        .filter(|isbn| !isbn.trim().is_empty())
    {
        let has = current
            .identifiers
            .iter()
            .any(|identifier| identifier.scheme.eq_ignore_ascii_case("isbn"));
        if !has {
            let mut identifiers = current.identifiers.clone();
            identifiers.push(lorebook_calibre::MetadataIdentifier {
                scheme: "isbn".into(),
                value: isbn.clone(),
            });
            edit.identifiers = Some(identifiers);
        }
    }
    edit.expected_modified = current.last_modified.clone();
    edit
}

fn edit_fields(edit: &lorebook_calibre::BookEdit) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if edit.authors.is_some() {
        fields.push("authors");
    }
    if edit.tags.is_some() {
        fields.push("tags");
    }
    if edit.languages.is_some() {
        fields.push("languages");
    }
    if edit.identifiers.is_some() {
        fields.push("identifiers");
    }
    fields
}

fn arg_i64(invocation: &CommandInvocation, key: &str) -> Result<i64, CommandError> {
    invocation
        .args
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| CommandError::InvalidArgs(format!("`{key}` must be an integer")))
}

fn arg_i64_or(
    invocation: &CommandInvocation,
    key: &str,
    default: i64,
) -> Result<i64, CommandError> {
    match invocation.args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_i64()
            .ok_or_else(|| CommandError::InvalidArgs(format!("`{key}` must be an integer"))),
    }
}

#[cfg(test)]
mod recent_tests {
    use super::*;

    #[test]
    fn recent_order_is_most_recent_first_and_deduplicated() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("recent.json");
        record_recent_in(&file, Path::new("/books/a"));
        record_recent_in(&file, Path::new("/books/b"));
        record_recent_in(&file, Path::new("/books/a"));
        assert_eq!(
            read_recent(&file),
            vec!["/books/a".to_string(), "/books/b".to_string()]
        );
    }
}
