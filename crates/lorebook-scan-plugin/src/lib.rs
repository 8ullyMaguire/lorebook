//! The scan plugin.
//!
//! A folder becomes books through the same kernel commands a palette, a CLI or
//! the UI call. The plugin owns no connection: it depends on `lorebook.library`
//! and asks that service for the open library, so there is exactly one writer.
//!
//! # R0 boundary
//!
//! `scan.run` records reference sources, parses filenames and proposes
//! duplicate pairs. It never writes a `managed` row. `scan.adopt` is the
//! explicit import action and takes a destination; making that destination a
//! Calibre book directory is R1's layout work, not a silent side effect here.

use lorebook_calibre::CalibreError;
use lorebook_kernel::{
    CommandError, CommandInvocation, CommandRegistry, CommandSpec, Context, EventBus, KernelError,
    Plugin, ServiceName,
};
use lorebook_library_plugin::LibraryService;
use lorebook_scan::resolve::{self, PairAction, PairReason};
use lorebook_scan::{self as scan_crate, ScanOptions, ScanRoot};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

#[derive(Debug, Default, Clone, Copy)]
pub struct ScanPlugin;

impl Plugin for ScanPlugin {
    fn name(&self) -> &'static str {
        "lorebook.scan"
    }

    fn dependencies(&self) -> &'static [ServiceName] {
        &["commands", "events", "library"]
    }

    fn provides(&self) -> &'static [ServiceName] {
        &[]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let library = ctx.require::<LibraryService>("library")?;
        let events = ctx.require::<EventBus>("events")?;

        register(
            ctx,
            CommandSpec::new("scan.run", "Scan a folder into the library's inbox")
                .arg("path", true)
                .arg("recursive", false)
                .arg("formats", false)
                .arg("follow_symlinks", false),
            {
                let library = library.clone();
                let events = events.clone();
                move |invocation| {
                    require_writable(&library)?;
                    let args: RunArgs = parse_args(&invocation)?;
                    let root = ScanRoot {
                        id: 0,
                        path: args.path.into(),
                        recursive: args.recursive.unwrap_or(true),
                    };
                    let options = ScanOptions {
                        formats: args
                            .formats
                            .unwrap_or_else(|| ScanOptions::default().formats),
                        follow_symlinks: args.follow_symlinks.unwrap_or(false),
                    };
                    let report =
                        with_scan(&library, |conn| scan_crate::scan(conn, &root, &options))?;
                    let value = serde_json::to_value(&report)
                        .map_err(|error| CommandError::Handler(error.to_string()))?;
                    events.emit("scan.finished", value.clone());
                    Ok(value)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("scan.inbox", "Unresolved inbox pairs and items"),
            {
                let library = library.clone();
                move |_invocation| {
                    let view = with_scan(&library, inbox_view)?;
                    serde_json::to_value(view)
                        .map_err(|error| CommandError::Handler(error.to_string()))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("scan.resolve", "Answer one inbox pair")
                .arg("item", true)
                .arg("action", true),
            {
                let library = library.clone();
                let events = events.clone();
                move |invocation| {
                    require_writable(&library)?;
                    let item = arg_i64(&invocation, "item")?;
                    let action = arg_string(&invocation, "action")?;
                    let action: PairAction = action.parse().map_err(|_| {
                        CommandError::InvalidArgs(
                            "`action` must be merge, keep_separate or defer".into(),
                        )
                    })?;
                    let outcome =
                        with_scan(&library, |conn| resolve::resolve_pair(conn, item, action))?;
                    let value = match outcome {
                        None => json!({"outcome": "noop"}),
                        Some(resolve::MergeOutcome::Merged {
                            kept_book,
                            kept_format,
                        }) => json!({
                            "outcome": "merged",
                            "keptBook": kept_book,
                            "keptFormat": kept_format,
                        }),
                        Some(resolve::MergeOutcome::KeptSeparate) => {
                            json!({"outcome": "keptSeparate"})
                        }
                        Some(resolve::MergeOutcome::Deferred) => json!({"outcome": "deferred"}),
                    };
                    events.emit("scan.resolved", value.clone());
                    Ok(value)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("scan.missing", "Sources whose file is gone"),
            {
                let library = library.clone();
                move |_invocation| {
                    let missing = with_scan(&library, list_missing)?;
                    serde_json::to_value(missing)
                        .map_err(|error| CommandError::Handler(error.to_string()))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("scan.locate", "Re-point a missing source at a moved file")
                .arg("source", true)
                .arg("path", true)
                .arg("force", false),
            {
                let library = library.clone();
                move |invocation| {
                    require_writable(&library)?;
                    let source = arg_i64(&invocation, "source")?;
                    let path = invocation
                        .args
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| CommandError::InvalidArgs("`path` is required".into()))?;
                    let force = invocation
                        .args
                        .get("force")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let located = with_scan(&library, |conn| {
                        scan_crate::locate_source(conn, source, std::path::Path::new(path), force)
                    })?;
                    serde_json::to_value(located)
                        .map_err(|error| CommandError::Handler(error.to_string()))
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("scan.import", "Import one source into the library")
                .arg("source", true)
                .arg("mode", false)
                .arg("index_text", false),
            {
                let library = library.clone();
                let events = events.clone();
                move |invocation| {
                    require_writable(&library)?;
                    let source = arg_i64(&invocation, "source")?;
                    let mode = invocation
                        .args
                        .get("mode")
                        .and_then(Value::as_str)
                        .unwrap_or("managed");
                    let mode = scan_crate::ImportMode::parse(mode).ok_or_else(|| {
                        CommandError::InvalidArgs(
                            "`mode` must be managed, symlink or reference".into(),
                        )
                    })?;
                    let root = library
                        .path()
                        .map_err(|error| CommandError::Handler(error.to_string()))?
                        .ok_or_else(|| CommandError::Handler("no library is open".into()))?;
                    let index_text = invocation
                        .args
                        .get("index_text")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let outcome = with_scan(&library, |conn| {
                        scan_crate::import_source(conn, source, Path::new(&root), mode)
                    })?;
                    let mut value = serde_json::to_value(&outcome)
                        .map_err(|error| CommandError::Handler(error.to_string()))?;
                    if index_text {
                        match library.index_text(outcome.book) {
                            Ok(chars) => value["indexedChars"] = json!(chars),
                            Err(error) => {
                                if let Some(warnings) = value["warnings"].as_array_mut() {
                                    warnings.push(json!(error.to_string()));
                                }
                            }
                        }
                    }
                    events.emit("scan.imported", value.clone());
                    Ok(value)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("scan.import_book", "Import every file of one book")
                .arg("book", true)
                .arg("mode", false),
            {
                let library = library.clone();
                let events = events.clone();
                move |invocation| {
                    require_writable(&library)?;
                    let book = arg_i64(&invocation, "book")?;
                    let mode = invocation
                        .args
                        .get("mode")
                        .and_then(Value::as_str)
                        .unwrap_or("managed");
                    let mode = scan_crate::ImportMode::parse(mode).ok_or_else(|| {
                        CommandError::InvalidArgs(
                            "`mode` must be managed, symlink or reference".into(),
                        )
                    })?;
                    let root = library
                        .path()
                        .map_err(|error| CommandError::Handler(error.to_string()))?
                        .ok_or_else(|| CommandError::Handler("no library is open".into()))?;
                    let outcomes = with_scan(&library, |conn| {
                        scan_crate::import_book(conn, book, Path::new(&root), mode)
                    })?;
                    let value = serde_json::to_value(&outcomes)
                        .map_err(|error| CommandError::Handler(error.to_string()))?;
                    events.emit("scan.imported", value.clone());
                    Ok(value)
                }
            },
        )?;

        register(
            ctx,
            CommandSpec::new("scan.adopt", "Copy one source to a managed destination")
                .arg("source", true)
                .arg("destination", true),
            {
                let library = library.clone();
                move |invocation| {
                    require_writable(&library)?;
                    let source = arg_i64(&invocation, "source")?;
                    let destination = arg_string(&invocation, "destination")?;
                    let path = with_scan(&library, |conn| {
                        scan_crate::adopt_source(conn, source, Path::new(&destination))
                    })?;
                    Ok(json!(path.display().to_string()))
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

fn with_scan<T>(
    library: &LibraryService,
    f: impl FnOnce(&Connection) -> Result<T, scan_crate::ScanError>,
) -> Result<T, CommandError> {
    library
        .with_library(|open| f(open.conn()).map_err(|error| CalibreError::Sql(error.to_string())))
        .map_err(|error| CommandError::Handler(error.to_string()))
}

/// Refuse a write command with a product message, not SQLite's raw
/// "attempt to write a readonly database". Read commands (`scan.inbox`,
/// `scan.missing`) deliberately skip this.
fn require_writable(library: &LibraryService) -> Result<(), CommandError> {
    if library
        .is_read_only()
        .map_err(|error| CommandError::Handler(error.to_string()))?
    {
        return Err(CommandError::Handler(
            "this library is open read-only; close it and reopen it read-write to change anything"
                .into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct RunArgs {
    path: String,
    recursive: Option<bool>,
    formats: Option<Vec<String>>,
    follow_symlinks: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct InboxView {
    pairs: Vec<PairDto>,
    items: Vec<ItemDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PairDto {
    inbox_item: i64,
    book: i64,
    book_title: String,
    other_book: i64,
    other_book_title: String,
    reason: String,
    evidence: String,
    confidence: f64,
    book_format: Option<String>,
    other_format: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ItemDto {
    id: i64,
    book: i64,
    book_title: String,
    reason: String,
    suggestion: String,
    confidence: f64,
    created_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MissingDto {
    source: i64,
    book: i64,
    book_title: String,
    format: String,
    path: String,
}

fn inbox_view(conn: &Connection) -> Result<InboxView, scan_crate::ScanError> {
    let pairs = resolve::list_pairs(conn)?;
    let pair_ids: std::collections::HashSet<i64> =
        pairs.iter().map(|pair| pair.inbox_item).collect();
    let items = lorebook_scan::inbox::list_unresolved(conn)?
        .into_iter()
        .filter(|item| !pair_ids.contains(&item.id))
        .map(|item| ItemDto {
            id: item.id,
            book: item.book,
            book_title: title_of(conn, item.book).ok().flatten().unwrap_or_default(),
            reason: item.reason,
            suggestion: item.suggestion,
            confidence: item.confidence,
            created_at: item.created_at,
        })
        .collect();

    let pairs = pairs
        .into_iter()
        .map(|pair| {
            Ok(PairDto {
                inbox_item: pair.inbox_item,
                book: pair.book,
                book_title: title_of(conn, pair.book)?.unwrap_or_default(),
                other_book: pair.other_book,
                other_book_title: title_of(conn, pair.other_book)?.unwrap_or_default(),
                reason: match pair.reason {
                    PairReason::ProbableCrossPost => "probable_cross_post",
                    PairReason::AmbiguousVersion => "ambiguous_version",
                }
                .to_string(),
                evidence: pair.evidence,
                confidence: pair.confidence,
                book_format: pair.book_format,
                other_format: pair.other_format,
            })
        })
        .collect::<Result<Vec<_>, scan_crate::ScanError>>()?;

    Ok(InboxView { pairs, items })
}

fn title_of(conn: &Connection, book: i64) -> Result<Option<String>, scan_crate::ScanError> {
    conn.query_row(
        "SELECT title FROM books WHERE id = ?1",
        params![book],
        |row| row.get::<_, String>(0),
    )
    .optional_title()
}

/// Small helper so the `OptionalExtension` import stays local to the one place
/// that needs it, without pulling `rusqlite`'s trait into every function.
trait OptionalTitle {
    fn optional_title(self) -> Result<Option<String>, scan_crate::ScanError>;
}

impl OptionalTitle for rusqlite::Result<String> {
    fn optional_title(self) -> Result<Option<String>, scan_crate::ScanError> {
        match self {
            Ok(title) => Ok(Some(title)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(error) => Err(scan_crate::ScanError::Sql(error.to_string())),
        }
    }
}

fn list_missing(conn: &Connection) -> Result<Vec<MissingDto>, scan_crate::ScanError> {
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.book, b.title, s.format, s.path
             FROM book_sources s JOIN books b ON b.id = s.book
             WHERE s.state = 'missing'
             ORDER BY s.id",
        )
        .map_err(|error| scan_crate::ScanError::Sql(error.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(MissingDto {
                source: row.get(0)?,
                book: row.get(1)?,
                book_title: row.get(2)?,
                format: row.get(3)?,
                path: row.get(4)?,
            })
        })
        .map_err(|error| scan_crate::ScanError::Sql(error.to_string()))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| scan_crate::ScanError::Sql(error.to_string()))
}

fn parse_args<T: serde::de::DeserializeOwned>(
    invocation: &CommandInvocation,
) -> Result<T, CommandError> {
    serde_json::from_value(invocation.args.clone())
        .map_err(|error| CommandError::InvalidArgs(error.to_string()))
}

fn arg_string(invocation: &CommandInvocation, key: &str) -> Result<String, CommandError> {
    invocation
        .args
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| CommandError::InvalidArgs(format!("`{key}` must be a string")))
}

fn arg_i64(invocation: &CommandInvocation, key: &str) -> Result<i64, CommandError> {
    invocation
        .args
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| CommandError::InvalidArgs(format!("`{key}` must be an integer")))
}
