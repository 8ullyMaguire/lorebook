//! A small, dependency-free CLI over a Lorebook library.
//!
//! Every subcommand goes through the same crate functions the desktop app and
//! its kernel commands use; the CLI is a second caller, not a second
//! implementation.
//!
//! ```text
//! lorebook --library DIR query "tag:sci-fi and rating:>=8"
//! lorebook --library DIR scan /path/to/inbox
//! lorebook --library DIR import /path/to/inbox
//! lorebook --library DIR export --out books.json
//! ```

use lorebook_calibre::{get_book_metadata, search_books, Library};
use lorebook_scan::{import_book, scan, ImportMode, ScanOptions, ScanRoot};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("lorebook: {message}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> &'static str {
    "usage: lorebook --library DIR <command>\n\
     \n\
     commands:\n\
       query <search> [--limit N] [--json]   search with Calibre syntax\n\
       scan <dir> [--recursive] [--json] [--formats epub,pdf,...]\n\
                                            report what a scan would add\n\
       import <dir> [--recursive] [--mode managed|reference|symlink] [--formats ...]\n\
       export [--out FILE] [--json]          metadata as JSON (stdout or file)\n\
       export-opf --out DIR                   one metadata.opf per book, Calibre's own format\n\
       apply-metadata FILE                   update books from an export file\n\
       apply-opf DIR                         apply DIR/<id>/metadata.opf back to its book\n\
       serve --addr IP:PORT --device name:key\n\
                                            read-only OPDS server, one key per device\n"
}

fn run(args: Vec<String>) -> Result<(), String> {
    let mut library = None;
    let mut positional = Vec::new();
    let mut flags = Vec::new();
    let mut at = 0;
    while at < args.len() {
        let arg = &args[at];
        match arg.as_str() {
            "--library" | "-l" => {
                at += 1;
                library = Some(PathBuf::from(args.get(at).ok_or("--library needs a path")?));
            }
            "--limit" | "--mode" | "--out" | "--addr" | "--device" | "--formats"
                if at + 1 < args.len() =>
            {
                flags.push(format!("{arg}={}", args[at + 1]));
                at += 1;
            }
            "--help" | "-h" => {
                print!("{}", usage());
                return Ok(());
            }
            _ if arg.starts_with("--") => {
                flags.push(arg.clone());
            }
            _ => positional.push(arg.clone()),
        }
        at += 1;
    }
    let library = library.ok_or("--library is required")?;
    let command = positional.first().ok_or("no command")?.clone();
    let rest: Vec<String> = positional.into_iter().skip(1).collect();

    if command == "serve" {
        let addr = flag_value(&flags, "--addr").unwrap_or("127.0.0.1:8080");
        let addr: std::net::SocketAddr =
            addr.parse().map_err(|e| format!("--addr {addr:?}: {e}"))?;
        let devices: Vec<lorebook_opds::Device> = flag_values(&flags, "--device")
            .iter()
            .map(|value| {
                let (name, key) = value
                    .split_once(':')
                    .ok_or_else(|| format!("--device wants name:key, got {value:?}"))?;
                if name.is_empty() || key.is_empty() {
                    return Err(format!("--device wants name:key, got {value:?}"));
                }
                Ok(lorebook_opds::Device {
                    name: name.into(),
                    key: key.into(),
                })
            })
            .collect::<Result<_, String>>()?;
        if devices.is_empty() {
            return Err("serve needs at least one --device name:key".into());
        }
        let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        runtime
            .block_on(lorebook_opds::serve(
                lorebook_opds::ServerConfig {
                    library: library.clone(),
                    devices,
                },
                addr,
            ))
            .map_err(|e| e.to_string())?;
        return Ok(());
    }

    let library = Library::open(&library).map_err(|e| e.to_string())?;
    match command.as_str() {
        "query" => {
            let query = rest.first().ok_or("query needs a search expression")?;
            let limit = flag_value(&flags, "--limit")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(50);
            let page = search_books(library.conn(), query, limit, 0).map_err(|e| e.to_string())?;
            if flags.iter().any(|f| f == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&page).map_err(|e| e.to_string())?
                );
            } else {
                for book in &page.books {
                    println!(
                        "{}\t{}\t{}",
                        book.id,
                        book.title,
                        if book.authors.is_empty() {
                            "—".to_string()
                        } else {
                            book.authors.join(", ")
                        }
                    );
                }
                eprintln!("{} matches", page.total);
            }
        }
        "scan" => {
            let dir = rest.first().ok_or("scan needs a directory")?;
            let report = run_scan(&library, Path::new(dir), &flags)?;
            if flags.iter().any(|f| f == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "added {} · duplicates {} · missing {} · errors {}",
                    report.added,
                    report.updated,
                    report.missing,
                    report.errors.len()
                );
            }
        }
        "import" => {
            let dir = rest.first().ok_or("import needs a directory")?;
            let mode = match flag_value(&flags, "--mode").unwrap_or("managed") {
                "managed" => ImportMode::Managed,
                "reference" => ImportMode::Reference,
                "symlink" => ImportMode::Symlink,
                other => return Err(format!("unknown import mode {other:?}")),
            };
            let report = run_scan(&library, Path::new(dir), &flags)?;
            let ids: Vec<i64> = {
                let mut stmt = library
                    .conn()
                    .prepare(
                        "SELECT DISTINCT book FROM book_sources WHERE state = 'ok' ORDER BY book",
                    )
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([], |r| r.get(0))
                    .map_err(|e| e.to_string())?;
                rows.collect::<std::result::Result<Vec<i64>, _>>()
                    .map_err(|e| e.to_string())?
            };
            let mut imported = 0;
            let mut warnings = 0;
            for id in ids {
                match import_book(library.conn(), id, library.path(), mode) {
                    Ok(outcomes) => {
                        imported += outcomes.len();
                        warnings += outcomes.iter().map(|o| o.warnings.len()).sum::<usize>();
                    }
                    Err(e) => return Err(format!("book {id}: {e}")),
                }
            }
            println!(
                "scanned {} added, imported {} files, {} warnings",
                report.added, imported, warnings
            );
        }
        "apply-metadata" => {
            let path = rest.first().ok_or("apply-metadata needs a JSON file")?;
            let text = std::fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?;
            let items: Vec<serde_json::Value> =
                serde_json::from_str(&text).map_err(|e| format!("parse {path}: {e}"))?;
            let mut updated = 0;
            for item in &items {
                let id = item["book"]["id"]
                    .as_i64()
                    .ok_or_else(|| "each item needs book.id".to_string())?;
                let book = &item["book"];
                let metadata = &item["metadata"];
                let edit = serde_json::json!({
                    "title": book["title"],
                    "authors": book["authors"],
                    "series": book["series"],
                    "seriesIndex": book["seriesIndex"],
                    "tags": book["tags"],
                    "publisher": metadata["publisher"],
                    "languages": metadata["languages"],
                    "identifiers": metadata["identifiers"],
                    "comments": metadata["comments"],
                    "expectedModified": metadata["lastModified"],
                });
                let edit: lorebook_calibre::BookEdit =
                    serde_json::from_value(edit).map_err(|e| format!("book {id}: {e}"))?;
                lorebook_calibre::update_book_metadata(library.conn(), id, &edit)
                    .map_err(|e| format!("book {id}: {e}"))?;
                updated += 1;
            }
            println!("updated {updated} books");
        }
        "export" => {
            let mut out = Vec::new();
            for book in lorebook_calibre::list_books(library.conn()).map_err(|e| e.to_string())? {
                let metadata = get_book_metadata(library.conn(), book.id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("book {} vanished", book.id))?;
                out.push(serde_json::json!({
                    "book": book,
                    "metadata": metadata,
                }));
            }
            let json = serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?;
            match flag_value(&flags, "--out") {
                Some(path) => {
                    std::fs::write(path, json).map_err(|e| format!("write {path}: {e}"))?
                }
                None => println!("{json}"),
            }
        }
        "export-opf" => {
            let dir = flag_value(&flags, "--out").ok_or("export-opf needs --out DIR")?;
            let dir = Path::new(dir);
            let mut exported = 0;
            for book in lorebook_calibre::list_books(library.conn()).map_err(|e| e.to_string())? {
                let metadata = get_book_metadata(library.conn(), book.id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("book {} vanished", book.id))?;
                let target = dir.join(book.id.to_string());
                std::fs::create_dir_all(&target)
                    .map_err(|e| format!("create {}: {e}", target.display()))?;
                let file = target.join("metadata.opf");
                std::fs::write(&file, lorebook_calibre::to_opf(&book, &metadata))
                    .map_err(|e| format!("write {}: {e}", file.display()))?;
                exported += 1;
            }
            println!("exported {exported} books to {}", dir.display());
        }
        "apply-opf" => {
            let dir = rest.first().ok_or("apply-opf needs a directory")?;
            let dir = Path::new(dir);
            let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
                .map_err(|e| format!("read {dir:?}: {e}"))?
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.join("metadata.opf").is_file())
                .collect();
            entries.sort();
            let mut updated = 0;
            for entry in entries {
                let file = entry.join("metadata.opf");
                let xml = std::fs::read_to_string(&file)
                    .map_err(|e| format!("read {}: {e}", file.display()))?;
                let doc = lorebook_calibre::from_opf(&xml)
                    .map_err(|e| format!("{}: {e}", file.display()))?;
                let by_uuid = match doc.uuid.as_deref() {
                    Some(uuid) => lorebook_calibre::find_by_uuid(library.conn(), uuid)
                        .map_err(|e| e.to_string())?,
                    None => None,
                };
                let by_folder = entry
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.parse::<i64>().ok())
                    .filter(|id| {
                        lorebook_calibre::get_book(library.conn(), *id)
                            .ok()
                            .flatten()
                            .is_some()
                    });
                let id = by_uuid.or(by_folder).ok_or_else(|| {
                    format!(
                        "{}: no book with uuid {} and no folder-named book in the library",
                        file.display(),
                        doc.uuid.as_deref().unwrap_or("-")
                    )
                })?;
                lorebook_calibre::apply_opf(library.conn(), id, &doc)
                    .map_err(|e| format!("book {id}: {e}"))?;
                updated += 1;
            }
            println!("updated {updated} books");
        }
        other => return Err(format!("unknown command {other:?}\n{}", usage())),
    }
    Ok(())
}

fn run_scan(
    library: &Library,
    dir: &Path,
    flags: &[String],
) -> Result<lorebook_scan::ScanReport, String> {
    let root = ScanRoot {
        id: 0,
        path: dir.to_path_buf(),
        recursive: flags.iter().any(|f| f == "--recursive"),
    };
    let mut opts = ScanOptions::default();
    if let Some(formats) = flag_value(flags, "--formats") {
        opts.formats = formats
            .split(',')
            .map(|f| f.trim().trim_start_matches('.').to_lowercase())
            .filter(|f| !f.is_empty())
            .collect();
    }
    scan(library.conn(), &root, &opts).map_err(|e| e.to_string())
}

/// `--flag value`, also accepting `--flag=value`.
fn flag_value<'a>(flags: &'a [String], name: &str) -> Option<&'a str> {
    flags.iter().find_map(|flag| {
        flag.strip_prefix(&format!("{name}="))
            .or_else(|| (flag == name).then_some(""))
    })
}

/// Every occurrence of a repeatable `--flag value`.
fn flag_values<'a>(flags: &'a [String], name: &str) -> Vec<&'a str> {
    let prefix = format!("{name}=");
    flags
        .iter()
        .filter_map(|flag| flag.strip_prefix(&prefix))
        .collect()
}
