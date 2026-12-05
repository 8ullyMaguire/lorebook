//! The Lorebook desktop app: a Tauri shell over the plugin kernel.
//!
//! The open library is owned by `lorebook.library`, not by Tauri state. Tauri
//! managed state holds only the kernel; every command below is a thin adapter
//! that invokes a registered command by id. The same commands are available to
//! a palette, a CLI and, eventually, a server.
//!
//! # Why the library lives behind a mutex, in the plugin
//!
//! [`rusqlite::Connection`] is `!Sync`, and a library is not a shared cache: one
//! open library at a time is the right shape. The mutex lives in
//! `LibraryService`, so no caller can hold it across an unrelated operation.
//!
//! # Why commands are thin
//!
//! Every Tauri command here is a boundary shim: validate the IPC shape, invoke
//! one kernel command, deserialize the result. No query, no business rule and
//! no formatting lives in this crate.

use std::sync::Arc;

use lorebook_builtins::BuiltinsPlugin;
use lorebook_kernel::Plugin;
use lorebook_kernel::{CommandRegistry, CorePlugin, Kernel};
use lorebook_library_plugin::{BookDto, BookPage, LibraryPlugin};
use lorebook_scan_plugin::ScanPlugin;
use serde::de::DeserializeOwned;
use tauri::{Emitter, Manager, State};

mod bundled_plugins;

/// Tauri managed state: the plugin kernel. The open library is a service
/// provided by `lorebook.library`, not a second state store here.
pub struct AppState {
    kernel: Kernel,
}

impl Default for AppState {
    fn default() -> Self {
        if std::env::var_os("LOREBOOK_COMMAND_HISTORY").is_none() {
            let base = std::env::var_os("XDG_DATA_HOME")
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(|home| std::path::PathBuf::from(home).join(".local/share"))
                });
            if let Some(base) = base {
                std::env::set_var(
                    "LOREBOOK_COMMAND_HISTORY",
                    base.join("lorebook").join("command-history.jsonl"),
                );
            }
        }
        let kernel = Kernel::new();
        kernel
            .load(Arc::new(CorePlugin))
            .expect("the core plugin must load");
        kernel
            .load(Arc::new(LibraryPlugin::default()))
            .expect("the library plugin must load");
        kernel
            .load(Arc::new(ScanPlugin))
            .expect("the scan plugin must load");
        kernel
            .load(Arc::new(BuiltinsPlugin))
            .expect("the builtins plugin must load");
        kernel
            .load(Arc::new(lorebook_wasm::CatalogPlugin::with_bundled(
                kernel.clone(),
                lorebook_wasm::default_plugin_dir(),
                bundled_plugins::all(),
            )))
            .expect("the WASM catalog must load");
        if let Some(dir) = lorebook_wasm::default_plugin_dir() {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut paths: Vec<_> = entries
                    .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                    .filter(|path| {
                        path.extension()
                            .is_some_and(|extension| extension == "wasm")
                    })
                    .collect();
                paths.sort();
                for path in paths {
                    match lorebook_wasm::WasmPlugin::from_file(&path) {
                        Ok(plugin) => {
                            if let Err(error) = kernel.load(Arc::new(plugin) as Arc<dyn Plugin>) {
                                eprintln!("wasm plugin {}: {error}", path.display());
                            }
                        }
                        Err(error) => eprintln!("wasm plugin {}: {error}", path.display()),
                    }
                }
            }
        }
        Self { kernel }
    }
}

/// Errors crossing the IPC boundary.
///
/// The kernel's errors are not `Serialize`, and the frontend cannot read a
/// Rust error type. This carries the message across as a string, which is what
/// the UI shows the user.
pub type IpcResult<T> = Result<T, String>;

// ---------------------------------------------------------------------------
// Command adapter
// ---------------------------------------------------------------------------

/// Invoke a kernel command and deserialize its JSON result. Every Tauri command
/// below uses this; none of them touches the library directly.
fn invoke<T: DeserializeOwned>(
    state: &State<AppState>,
    name: &str,
    args: serde_json::Value,
) -> IpcResult<T> {
    let commands = state
        .kernel
        .require_service::<CommandRegistry>("commands")
        .map_err(|error| error.to_string())?;
    let value = commands
        .invoke(name, args)
        .map_err(|error| error.to_string())?;
    serde_json::from_value(value).map_err(|error| format!("{name}: {error}"))
}

/// Open an existing Calibre library. Returns the book count.
#[tauri::command]
fn open_library(path: String, read_only: Option<bool>, state: State<AppState>) -> IpcResult<i64> {
    invoke(
        &state,
        "library.open",
        serde_json::json!({ "path": path, "read_only": read_only.unwrap_or(false) }),
    )
}

/// Create a library that Calibre itself can open. Returns the book count.
#[tauri::command]
fn create_library(path: String, state: State<AppState>) -> IpcResult<i64> {
    invoke(
        &state,
        "library.create",
        serde_json::json!({ "path": path }),
    )
}

/// Close the open library, if any. Idempotent.
#[tauri::command]
fn close_library(state: State<AppState>) -> IpcResult<()> {
    invoke(&state, "library.close", serde_json::json!({}))
}

/// Path of the open library, for the window title.
#[tauri::command]
fn library_path(state: State<AppState>) -> IpcResult<Option<String>> {
    invoke(&state, "library.path", serde_json::json!({}))
}

/// Whether the open library is read-only.
#[tauri::command]
fn library_read_only(state: State<AppState>) -> IpcResult<bool> {
    invoke(&state, "library.read_only", serde_json::json!({}))
}

/// One page of books. Clamped by the core's `PAGE_MAX_LIMIT`.
#[tauri::command]
fn list_books(limit: i64, offset: i64, state: State<AppState>) -> IpcResult<BookPage> {
    invoke(
        &state,
        "library.list",
        serde_json::json!({ "limit": limit, "offset": offset }),
    )
}

/// Calibre-style search over the open library.
#[tauri::command]
fn search_books(
    query: String,
    limit: i64,
    offset: i64,
    state: State<AppState>,
) -> IpcResult<BookPage> {
    invoke(
        &state,
        "book.search",
        serde_json::json!({ "query": query, "limit": limit, "offset": offset }),
    )
}

/// Saved searches for the open library.
#[tauri::command]
fn saved_searches(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "search.saved", serde_json::json!({}))
}

#[tauri::command]
fn save_search(
    name: String,
    query: String,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "search.save",
        serde_json::json!({ "name": name, "query": query }),
    )
}

#[tauri::command]
fn delete_search(name: String, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "search.delete", serde_json::json!({ "name": name }))
}

#[tauri::command]
fn fts_status(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "fts.status", serde_json::json!({}))
}

#[tauri::command]
fn fts_reindex(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "fts.reindex", serde_json::json!({}))
}

#[tauri::command]
fn fts_text_status(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "fts.text_status", serde_json::json!({}))
}

#[tauri::command]
fn fts_index_text(book: i64, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "fts.index_text",
        serde_json::json!({ "book": book }),
    )
}

#[tauri::command]
async fn fts_index_all(state: State<'_, AppState>) -> IpcResult<serde_json::Value> {
    let commands = state
        .kernel
        .require_service::<CommandRegistry>("commands")
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        commands.invoke("fts.index_all", serde_json::json!({}))
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

#[tauri::command]
fn fts_text_search(
    query: String,
    limit: i64,
    offset: i64,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "fts.text_search",
        serde_json::json!({ "query": query, "limit": limit, "offset": offset }),
    )
}

#[tauri::command]
fn fts_search(
    query: String,
    limit: i64,
    offset: i64,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "fts.search",
        serde_json::json!({ "query": query, "limit": limit, "offset": offset }),
    )
}

#[tauri::command]
fn facet_counts(facet: String, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "browse.facets",
        serde_json::json!({ "facet": facet }),
    )
}

#[tauri::command]
fn virtual_libraries(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "library.virtuals", serde_json::json!({}))
}

/// One book in full, including its formats and file sources.
#[tauri::command]
fn get_book(id: i64, state: State<AppState>) -> IpcResult<Option<BookDto>> {
    invoke(&state, "library.get", serde_json::json!({ "id": id }))
}

/// Apply a partial metadata edit. The shape is `BookEdit` in `lorebook-calibre`.
#[tauri::command]
fn update_book(id: i64, edit: serde_json::Value, state: State<AppState>) -> IpcResult<BookDto> {
    invoke(
        &state,
        "book.update",
        serde_json::json!({ "id": id, "edit": edit }),
    )
}

/// Apply one tag/publisher/series/language edit to many books.
#[tauri::command]
fn bulk_update_books(
    books: Vec<i64>,
    edit: serde_json::Value,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "book.bulk_update",
        serde_json::json!({ "books": books, "edit": edit }),
    )
}

/// Read an EPUB's spine documents.
#[tauri::command]
fn book_chapters(book: i64, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "book.chapters", serde_json::json!({ "book": book }))
}

/// A reading position for one book/format/device.
#[tauri::command]
fn get_reading_state(
    book: i64,
    format: String,
    device: String,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "reading.get",
        serde_json::json!({ "book": book, "format": format, "device": device }),
    )
}

/// Record a reading position.
#[tauri::command]
fn set_reading_state(
    book: i64,
    format: String,
    device: String,
    cfi: Option<String>,
    chapter: Option<usize>,
    pos_frac: f64,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "reading.set",
        serde_json::json!({
            "book": book,
            "format": format,
            "device": device,
            "cfi": cfi.unwrap_or_default(),
            "chapter": chapter,
            "posFrac": pos_frac,
        }),
    )
}

/// Latest reading position per book for one device.
#[tauri::command]
fn reading_page(
    book_ids: Vec<i64>,
    device: String,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "reading.list",
        serde_json::json!({ "book_ids": book_ids, "device": device }),
    )
}

/// Custom column values for a page of books.
#[tauri::command]
fn custom_values_page(books: Vec<i64>, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "library.custom_values_page",
        serde_json::json!({ "books": books }),
    )
}

/// The merged global and library profile.
#[tauri::command]
fn load_profile(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "profile.load", serde_json::json!({}))
}

/// Create or replace a view in the library profile.
#[tauri::command]
fn save_profile_view(
    name: String,
    query: String,
    columns: Vec<String>,
    sort: Option<String>,
    group_by: Option<String>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "profile.save_view",
        serde_json::json!({
            "name": name,
            "query": query,
            "columns": columns,
            "sort": sort,
            "groupBy": group_by,
        }),
    )
}

/// Reorder saved views in the library profile.
#[tauri::command]
fn reorder_profile_views(
    names: Vec<String>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "profile.reorder_views",
        serde_json::json!({ "names": names }),
    )
}

/// Write the merged profile as TOML.
#[tauri::command]
fn export_profile(path: String, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "profile.export",
        serde_json::json!({ "path": path }),
    )
}

/// Recently opened libraries.
#[tauri::command]
fn recent_libraries(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "library.recent", serde_json::json!({}))
}

/// Metadata provider commands.
#[tauri::command]
fn metadata_providers(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "metadata.providers", serde_json::json!({}))
}

#[tauri::command]
fn metadata_search(
    provider: String,
    query: String,
    key: Option<String>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "metadata.search",
        serde_json::json!({"provider": provider, "query": query, "key": key}),
    )
}

#[tauri::command]
fn metadata_apply(
    book: i64,
    suggestion: serde_json::Value,
    fields: Vec<String>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "metadata.apply",
        serde_json::json!({"book": book, "suggestion": suggestion, "fields": fields}),
    )
}

/// Custom-column commands.
#[tauri::command]
fn list_columns(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "column.list", serde_json::json!({}))
}

#[tauri::command]
fn create_column(
    label: String,
    name: String,
    datatype: String,
    multiple: bool,
    enum_values: Vec<String>,
    template: Option<String>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "column.create",
        serde_json::json!({
            "label": label,
            "name": name,
            "datatype": datatype,
            "multiple": multiple,
            "enumValues": enum_values,
            "template": template
        }),
    )
}

#[tauri::command]
fn arrange_columns(
    columns: Vec<serde_json::Value>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "column.arrange",
        serde_json::json!({ "columns": columns }),
    )
}

#[tauri::command]
fn rename_column(
    label: String,
    name: String,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "column.rename",
        serde_json::json!({ "label": label, "name": name }),
    )
}

#[tauri::command]
fn set_column_template(
    label: String,
    template: String,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "column.set_template",
        serde_json::json!({ "label": label, "template": template }),
    )
}

#[tauri::command]
fn set_column_format(
    label: String,
    date_format: Option<String>,
    number_format: Option<String>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "column.set_format",
        serde_json::json!({
            "label": label,
            "dateFormat": date_format,
            "numberFormat": number_format
        }),
    )
}

#[tauri::command]
fn delete_column(label: String, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "column.delete",
        serde_json::json!({ "label": label }),
    )
}

#[tauri::command]
fn custom_values(book: i64, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "column.values", serde_json::json!({ "book": book }))
}

#[tauri::command]
fn set_custom_value(
    book: i64,
    label: String,
    value: serde_json::Value,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "column.set",
        serde_json::json!({ "book": book, "label": label, "value": value }),
    )
}

/// Diff two books before merging.
#[tauri::command]
fn merge_preview(keeper: i64, loser: i64, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "book.merge_preview",
        serde_json::json!({ "keeper": keeper, "loser": loser }),
    )
}

/// Merge one book into another.
#[tauri::command]
fn merge_books(keeper: i64, loser: i64, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "book.merge",
        serde_json::json!({ "keeper": keeper, "loser": loser }),
    )
}

/// Move books to the library trash (files under `.lorebook-trash`).
#[tauri::command]
fn trash_books(books: Vec<i64>, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "book.trash", serde_json::json!({ "books": books }))
}

/// List the library trash.
#[tauri::command]
fn list_trash(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "library.trash", serde_json::json!({}))
}

/// Restore books from the trash.
#[tauri::command]
fn restore_books(trash: Vec<i64>, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "book.restore",
        serde_json::json!({ "trash": trash }),
    )
}

/// Replace a book's cover. The image is copied; the original is untouched.
#[tauri::command]
fn set_book_cover(book: i64, path: String, state: State<AppState>) -> IpcResult<BookDto> {
    invoke(
        &state,
        "book.set_cover",
        serde_json::json!({ "book": book, "path": path }),
    )
}

/// Scan a folder into the open library. The report is the plugin's JSON shape.
#[tauri::command]
fn scan_directory(
    path: String,
    recursive: bool,
    follow_symlinks: bool,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "scan.run",
        serde_json::json!({
            "path": path,
            "recursive": recursive,
            "follow_symlinks": follow_symlinks,
        }),
    )
}

/// Unresolved inbox pairs and single-file items.
#[tauri::command]
fn list_inbox(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "scan.inbox", serde_json::json!({}))
}

/// Answer one inbox pair: `merge`, `keep_separate` or `defer`.
#[tauri::command]
fn resolve_inbox(
    item: i64,
    action: String,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "scan.resolve",
        serde_json::json!({ "item": item, "action": action }),
    )
}

/// Sources whose file has gone missing.
#[tauri::command]
fn missing_sources(state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(&state, "scan.missing", serde_json::json!({}))
}

/// Re-point a missing source at the file's new location.
#[tauri::command]
fn locate_source(
    source: i64,
    path: String,
    force: Option<bool>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "scan.locate",
        serde_json::json!({
            "source": source,
            "path": path,
            "force": force.unwrap_or(false),
        }),
    )
}

/// Copy one scanned source to a destination and mark it managed.
#[tauri::command]
fn adopt_source(source: i64, destination: String, state: State<AppState>) -> IpcResult<String> {
    invoke(
        &state,
        "scan.adopt",
        serde_json::json!({ "source": source, "destination": destination }),
    )
}

/// Import one source into the open library. `mode` defaults to `managed`.
#[tauri::command]
fn import_source(
    source: i64,
    mode: Option<String>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "scan.import",
        serde_json::json!({ "source": source, "mode": mode.unwrap_or_else(|| "managed".into()) }),
    )
}

/// Import every file of one book. `mode` defaults to `managed`.
#[tauri::command]
fn import_book(
    book: i64,
    mode: Option<String>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "scan.import_book",
        serde_json::json!({ "book": book, "mode": mode.unwrap_or_else(|| "managed".into()) }),
    )
}

/// Every command the loaded plugins registered. A palette or CLI can discover
/// the surface without knowing which plugin provided it.
#[tauri::command]
fn kernel_commands(state: State<AppState>) -> IpcResult<Vec<lorebook_kernel::CommandInfo>> {
    let commands = state
        .kernel
        .require_service::<CommandRegistry>("commands")
        .map_err(|error| error.to_string())?;
    Ok(commands.list())
}

#[tauri::command]
fn command_history(limit: Option<usize>, state: State<AppState>) -> IpcResult<serde_json::Value> {
    invoke(
        &state,
        "core.history",
        serde_json::json!({ "limit": limit.unwrap_or(20) }),
    )
}

/// Invoke a command by id. This is deliberately generic: the UI calls the same
/// registry the CLI and future plugins call, instead of growing one Tauri
/// command per button.
#[tauri::command]
fn kernel_invoke(
    name: String,
    args: Option<serde_json::Value>,
    state: State<AppState>,
) -> IpcResult<serde_json::Value> {
    let commands = state
        .kernel
        .require_service::<CommandRegistry>("commands")
        .map_err(|error| error.to_string())?;
    commands
        .invoke(&name, args.unwrap_or_else(|| serde_json::json!({})))
        .map_err(|error| error.to_string())
}

/// Restart the desktop process after an installed update. The updater plugin
/// verifies and installs the payload; this command only relaunches the shell.
#[tauri::command]
fn restart_app(app: tauri::AppHandle) {
    app.restart();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let state = AppState::default();
            if let Ok(events) = state
                .kernel
                .require_service::<lorebook_kernel::EventBus>("events")
            {
                let handle = app.handle().clone();
                events.on("fts.index.progress", move |event| {
                    let _ = handle.emit("lorebook://fts-progress", event.payload.clone());
                });
            }
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            open_library,
            create_library,
            close_library,
            library_path,
            library_read_only,
            list_books,
            search_books,
            saved_searches,
            save_search,
            delete_search,
            fts_status,
            fts_reindex,
            fts_search,
            fts_text_status,
            fts_index_text,
            fts_index_all,
            fts_text_search,
            facet_counts,
            virtual_libraries,
            get_book,
            update_book,
            bulk_update_books,
            set_book_cover,
            book_chapters,
            get_reading_state,
            set_reading_state,
            reading_page,
            custom_values_page,
            load_profile,
            export_profile,
            save_profile_view,
            reorder_profile_views,
            recent_libraries,
            metadata_providers,
            metadata_search,
            metadata_apply,
            list_columns,
            create_column,
            arrange_columns,
            rename_column,
            set_column_template,
            set_column_format,
            delete_column,
            custom_values,
            set_custom_value,
            merge_preview,
            merge_books,
            trash_books,
            list_trash,
            restore_books,
            scan_directory,
            list_inbox,
            resolve_inbox,
            missing_sources,
            locate_source,
            adopt_source,
            import_source,
            import_book,
            kernel_commands,
            kernel_invoke,
            command_history,
            restart_app,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Lorebook");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_state_loads_the_core_plugin_and_its_commands() {
        let state = AppState::default();
        let commands = state
            .kernel
            .require_service::<CommandRegistry>("commands")
            .expect("core plugin provides commands");

        assert!(commands.contains("core.ping"));
        assert_eq!(
            commands.invoke("core.ping", serde_json::json!({})).unwrap(),
            serde_json::json!({"pong": true})
        );
    }

    #[test]
    fn the_app_state_loads_the_library_plugin_and_its_commands() {
        let state = AppState::default();
        assert!(state.kernel.is_active("lorebook.library"));

        let commands = state
            .kernel
            .require_service::<CommandRegistry>("commands")
            .expect("core plugin provides commands");
        assert!(commands.contains("library.open"));
        assert!(commands.contains("library.create"));
        assert!(commands.contains("library.close"));
        assert!(commands.contains("library.path"));
        assert!(commands.contains("library.list"));
        assert!(commands.contains("library.get"));

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("lorebook-app-test-{nonce}"));

        let count = commands
            .invoke(
                "library.create",
                serde_json::json!({ "path": path.to_string_lossy() }),
            )
            .expect("create a library through the registry");
        assert_eq!(count, serde_json::json!(0));

        let page = commands
            .invoke(
                "library.list",
                serde_json::json!({ "limit": 10, "offset": 0 }),
            )
            .expect("list an empty library through the registry");
        assert_eq!(page["total"], serde_json::json!(0));

        commands
            .invoke("library.close", serde_json::json!({}))
            .expect("close through the registry");
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn the_app_state_loads_the_scan_plugin_and_its_commands() {
        let state = AppState::default();
        assert!(state.kernel.is_active("lorebook.scan"));

        let commands = state
            .kernel
            .require_service::<CommandRegistry>("commands")
            .expect("core plugin provides commands");
        assert!(commands.contains("scan.run"));
        assert!(commands.contains("scan.inbox"));
        assert!(commands.contains("scan.resolve"));

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("lorebook-app-scan-{nonce}"));
        std::fs::create_dir_all(root.join("books")).unwrap();
        std::fs::write(root.join("books/Author - Title.epub"), b"book").unwrap();

        commands
            .invoke(
                "library.create",
                serde_json::json!({ "path": root.join("library").to_string_lossy() }),
            )
            .expect("create a library through the registry");
        let report = commands
            .invoke(
                "scan.run",
                serde_json::json!({ "path": root.join("books").to_string_lossy() }),
            )
            .expect("scan through the registry");
        assert_eq!(report["added"], serde_json::json!(1));

        std::fs::remove_dir_all(&root).ok();
    }
}
