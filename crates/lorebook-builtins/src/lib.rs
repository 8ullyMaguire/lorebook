//! Built-in tools, packaged as a plugin.
//!
//! They are deliberately small and public-facing: each one is a command over
//! the library service, so a future WASM plugin can do the same thing without
//! a new kernel feature. No built-in reaches around the service into SQLite.

use lorebook_calibre::{list_sources, set_custom_value};
use lorebook_kernel::{
    CommandError, CommandInvocation, CommandRegistry, CommandSpec, Context, KernelError, Plugin,
};
use lorebook_library_plugin::LibraryService;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct BuiltinsPlugin;

impl Plugin for BuiltinsPlugin {
    fn name(&self) -> &'static str {
        "lorebook.builtins"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["commands", "library"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let library = ctx.require::<LibraryService>("library")?;
        let commands = ctx.require::<CommandRegistry>("commands")?;

        let for_pages = library.clone();
        commands.register(
            CommandSpec::new(
                "builtin.count_pages",
                "Count pages from the book's own container and optionally store them",
            )
            .arg("book", true)
            .arg("column", false),
            move |invocation| count_pages(&for_pages, invocation),
        )?;

        let for_split = library.clone();
        commands.register(
            CommandSpec::new(
                "builtin.epub_split",
                "Split an EPUB into one EPUB per spine document",
            )
            .arg("book", true)
            .arg("out_dir", true),
            move |invocation| split_epub(&for_split, invocation),
        )?;

        let for_merge = library.clone();
        commands.register(
            CommandSpec::new("builtin.epub_merge", "Merge EPUBs into one edition")
                .arg("books", true)
                .arg("out", true)
                .arg("title", false),
            move |invocation| merge_epubs(&for_merge, invocation),
        )?;

        let for_save = library.clone();
        commands.register(
            CommandSpec::new(
                "builtin.save_to_disk",
                "Copy book files under a rendered template path",
            )
            .arg("books", true)
            .arg("template", true)
            .arg("dest", true),
            move |invocation| save_to_disk(&for_save, invocation),
        )?;

        let for_convert = library.clone();
        commands.register(
            CommandSpec::new(
                "builtin.convert",
                "Convert a book to another format with ebook-convert (export)",
            )
            .arg("book", true)
            .arg("format", true)
            .arg("out", true),
            move |invocation| convert(&for_convert, invocation),
        )?;

        let for_names = library.clone();
        commands.register(
            CommandSpec::new(
                "builtin.filename_metadata",
                "Parse title/author/series from a filename pattern",
            )
            .arg("book", true)
            .arg("pattern", false),
            move |invocation| filename_metadata(&for_names, invocation),
        )?;

        Ok(())
    }
}

fn count_pages(
    library: &LibraryService,
    invocation: CommandInvocation,
) -> Result<Value, CommandError> {
    let book = arg_i64(&invocation, "book")?;
    let column = invocation
        .args
        .get("column")
        .and_then(Value::as_str)
        .map(str::to_string);
    let sources = library
        .with_library(|opened| list_sources(opened.conn(), book))
        .map_err(command_error)?;
    let source = sources
        .iter()
        .find(|source| source.state.is_usable())
        .ok_or_else(|| CommandError::Handler(format!("book {book} has no usable file")))?;
    let path = PathBuf::from(&source.path);
    let pages = lorebook_extract::page_count(&path)
        .map_err(|e| CommandError::Handler(format!("{}: {e}", path.display())))?;
    if let Some(column) = &column {
        let value = json!(pages);
        library
            .with_library(|opened| set_custom_value(opened.conn(), book, column, &value))
            .map_err(command_error)?;
    }
    Ok(json!({ "book": book, "pages": pages, "format": source.format }))
}

fn epub_chapters_for(
    library: &LibraryService,
    book: i64,
) -> Result<Vec<lorebook_extract::Chapter>, CommandError> {
    let sources = library
        .with_library(|opened| list_sources(opened.conn(), book))
        .map_err(command_error)?;
    let source = sources
        .iter()
        .find(|source| source.format.eq_ignore_ascii_case("epub") && source.state.is_usable())
        .ok_or_else(|| CommandError::Handler(format!("book {book} has no usable EPUB")))?;
    lorebook_extract::epub_chapters(PathBuf::from(&source.path).as_path())
        .map_err(|e| CommandError::Handler(e.to_string()))
}

fn split_epub(
    library: &LibraryService,
    invocation: CommandInvocation,
) -> Result<Value, CommandError> {
    let book = arg_i64(&invocation, "book")?;
    let dir = invocation
        .args
        .get("out_dir")
        .and_then(Value::as_str)
        .ok_or_else(|| CommandError::InvalidArgs("out_dir is required".into()))?;
    std::fs::create_dir_all(dir)
        .map_err(|e| CommandError::Handler(format!("create {dir}: {e}")))?;
    let chapters = epub_chapters_for(library, book)?;
    let mut outputs = Vec::new();
    for chapter in &chapters {
        let out = PathBuf::from(dir).join(format!("book-{book}-{:03}.epub", chapter.index + 1));
        write_epub(&out, &chapter.title, std::slice::from_ref(chapter))
            .map_err(|e| CommandError::Handler(format!("{}: {e}", out.display())))?;
        outputs.push(out.to_string_lossy().into_owned());
    }
    Ok(json!({ "book": book, "files": outputs, "chapters": chapters.len() }))
}

fn merge_epubs(
    library: &LibraryService,
    invocation: CommandInvocation,
) -> Result<Value, CommandError> {
    let books = invocation
        .args
        .get("books")
        .and_then(Value::as_array)
        .ok_or_else(|| CommandError::InvalidArgs("books must be an array".into()))?;
    let out = invocation
        .args
        .get("out")
        .and_then(Value::as_str)
        .ok_or_else(|| CommandError::InvalidArgs("out is required".into()))?;
    let title = invocation
        .args
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Merged edition");
    let mut chapters = Vec::new();
    let mut ids = Vec::new();
    for value in books {
        let book = value
            .as_i64()
            .ok_or_else(|| CommandError::InvalidArgs("books must contain integers".into()))?;
        ids.push(book);
        chapters.extend(epub_chapters_for(library, book)?);
    }
    if chapters.is_empty() {
        return Err(CommandError::Handler("no chapters to merge".into()));
    }
    let out = PathBuf::from(out);
    write_epub(&out, title, &chapters)
        .map_err(|e| CommandError::Handler(format!("{}: {e}", out.display())))?;
    Ok(json!({ "books": ids, "out": out.to_string_lossy(), "chapters": chapters.len() }))
}

fn write_epub(
    out: &std::path::Path,
    title: &str,
    chapters: &[lorebook_extract::Chapter],
) -> Result<(), String> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    let file = std::fs::File::create(out).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipWriter::new(file);
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated =
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("mimetype", stored)
        .map_err(|e| e.to_string())?;
    zip.write_all(b"application/epub+zip")
        .map_err(|e| e.to_string())?;
    zip.start_file("META-INF/container.xml", deflated)
        .map_err(|e| e.to_string())?;
    zip.write_all(
        br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
    )
    .map_err(|e| e.to_string())?;

    let mut manifest = String::new();
    let mut spine = String::new();
    for (index, chapter) in chapters.iter().enumerate() {
        let name = format!("chapter-{:04}.xhtml", index + 1);
        zip.start_file(format!("OEBPS/{name}"), deflated)
            .map_err(|e| e.to_string())?;
        zip.write_all(chapter.html.as_bytes())
            .map_err(|e| e.to_string())?;
        manifest.push_str(&format!(
            "<item id=\"c{index}\" href=\"{name}\" media-type=\"application/xhtml+xml\"/>"
        ));
        spine.push_str(&format!("<itemref idref=\"c{index}\"/>"));
    }
    let opf = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"id\">\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
         <dc:identifier id=\"id\">urn:lorebook:{}</dc:identifier>\
         <dc:title>{}</dc:title><dc:language>en</dc:language></metadata>\
         <manifest>{manifest}</manifest><spine>{spine}</spine></package>",
        out.file_stem().unwrap_or_default().to_string_lossy(),
        xml_escape(title)
    );
    zip.start_file("OEBPS/content.opf", deflated)
        .map_err(|e| e.to_string())?;
    zip.write_all(opf.as_bytes()).map_err(|e| e.to_string())?;
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn save_to_disk(
    library: &LibraryService,
    invocation: CommandInvocation,
) -> Result<Value, CommandError> {
    let books = invocation
        .args
        .get("books")
        .and_then(Value::as_array)
        .ok_or_else(|| CommandError::InvalidArgs("books must be an array".into()))?;
    let template = invocation
        .args
        .get("template")
        .and_then(Value::as_str)
        .ok_or_else(|| CommandError::InvalidArgs("template is required".into()))?;
    let dest = invocation
        .args
        .get("dest")
        .and_then(Value::as_str)
        .ok_or_else(|| CommandError::InvalidArgs("dest is required".into()))?;
    let template = lorebook_template::Template::parse(template)
        .map_err(|e| CommandError::InvalidArgs(e.to_string()))?;
    let mut files = Vec::new();
    for value in books {
        let id = value
            .as_i64()
            .ok_or_else(|| CommandError::InvalidArgs("books must contain integers".into()))?;
        let (book, sources) = library
            .with_library(|opened| {
                let book = lorebook_calibre::get_book(opened.conn(), id)?.ok_or_else(|| {
                    lorebook_calibre::CalibreError::Invalid(format!("book {id} does not exist"))
                })?;
                let sources = lorebook_calibre::list_sources(opened.conn(), id)?;
                Ok((book, sources))
            })
            .map_err(command_error)?;
        let mut context = std::collections::HashMap::new();
        context.insert("title".to_string(), book.title.clone());
        context.insert("authors".to_string(), book.authors.join(" & "));
        context.insert(
            "author_sort".to_string(),
            book.author_sort.clone().unwrap_or_default(),
        );
        context.insert(
            "series".to_string(),
            book.series.clone().unwrap_or_default(),
        );
        context.insert("series_index".to_string(), book.series_index.to_string());
        context.insert("id".to_string(), id.to_string());
        context.insert(
            "formats".to_string(),
            book.sources
                .iter()
                .map(|s| s.format.clone())
                .collect::<Vec<_>>()
                .join(","),
        );
        let rendered = template.render(&context);
        let relative = if rendered.trim().is_empty() {
            PathBuf::new()
        } else {
            safe_relative(&rendered)?
        };
        let directory = PathBuf::from(dest).join(&relative);
        std::fs::create_dir_all(&directory)
            .map_err(|e| CommandError::Handler(format!("create {}: {e}", directory.display())))?;
        for source in sources.iter().filter(|source| source.state.is_usable()) {
            let name = Path::new(&source.path)
                .file_name()
                .ok_or_else(|| CommandError::Handler("source has no filename".into()))?;
            let out = directory.join(name);
            std::fs::copy(&source.path, &out).map_err(|e| {
                CommandError::Handler(format!(
                    "copy {} to {}: {e}",
                    source.path.display(),
                    out.display()
                ))
            })?;
            files.push(out.to_string_lossy().into_owned());
        }
    }
    Ok(json!({ "files": files }))
}

fn safe_relative(rendered: &str) -> Result<PathBuf, CommandError> {
    let mut out = PathBuf::new();
    for part in rendered.split('/').filter(|part| !part.trim().is_empty()) {
        let part = part.trim();
        if part == "." || part == ".." || part.contains('\\') {
            return Err(CommandError::InvalidArgs(format!(
                "unsafe path component {part:?}"
            )));
        }
        let clean: String = part
            .chars()
            .map(|ch| match ch {
                ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
                _ => ch,
            })
            .collect();
        out.push(clean);
    }
    if out.as_os_str().is_empty() {
        return Err(CommandError::InvalidArgs(
            "template rendered an empty path".into(),
        ));
    }
    Ok(out)
}

fn convert(library: &LibraryService, invocation: CommandInvocation) -> Result<Value, CommandError> {
    let book = arg_i64(&invocation, "book")?;
    let format = invocation
        .args
        .get("format")
        .and_then(Value::as_str)
        .ok_or_else(|| CommandError::InvalidArgs("format is required".into()))?
        .to_ascii_lowercase();
    let out = invocation
        .args
        .get("out")
        .and_then(Value::as_str)
        .ok_or_else(|| CommandError::InvalidArgs("out is required".into()))?;
    const ALLOWED: &[&str] = &["epub", "mobi", "azw3", "pdf", "txt", "docx", "htmlz"];
    if !ALLOWED.contains(&format.as_str()) {
        return Err(CommandError::InvalidArgs(format!(
            "format must be one of {ALLOWED:?}"
        )));
    }
    let sources = library
        .with_library(|opened| list_sources(opened.conn(), book))
        .map_err(command_error)?;
    let source = sources
        .iter()
        .find(|source| source.state.is_usable())
        .ok_or_else(|| CommandError::Handler(format!("book {book} has no usable file")))?;
    let output = std::process::Command::new("ebook-convert")
        .arg(&source.path)
        .arg(out)
        .output()
        .map_err(|e| CommandError::Handler(format!("ebook-convert: {e}")))?;
    if !output.status.success() {
        return Err(CommandError::Handler(format!(
            "ebook-convert failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let bytes = std::fs::metadata(out)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    Ok(json!({ "book": book, "from": source.format, "format": format, "out": out, "bytes": bytes }))
}

fn filename_metadata(
    library: &LibraryService,
    invocation: CommandInvocation,
) -> Result<Value, CommandError> {
    let book = arg_i64(&invocation, "book")?;
    let pattern = invocation
        .args
        .get("pattern")
        .and_then(Value::as_str)
        .unwrap_or("{author} - {title}")
        .to_string();
    let sources = library
        .with_library(|opened| list_sources(opened.conn(), book))
        .map_err(command_error)?;
    let source = sources
        .iter()
        .find(|source| source.state.is_usable())
        .ok_or_else(|| CommandError::Handler(format!("book {book} has no usable file")))?;
    let stem = PathBuf::from(&source.path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .ok_or_else(|| CommandError::Handler("source has no filename".into()))?;
    let parsed = parse_filename(&stem, &pattern)
        .ok_or_else(|| CommandError::Handler(format!("{stem:?} does not match {pattern:?}")))?;
    Ok(json!({ "book": book, "parsed": parsed, "filename": stem }))
}

/// Parse a filename against a literal pattern with `{name}` placeholders.
///
/// The last placeholder takes the rest of the string; earlier placeholders stop
/// at the next literal. This intentionally supports no optional syntax: a
/// pattern either matches or it does not, and a caller sees the difference.
pub fn parse_filename(filename: &str, pattern: &str) -> Option<BTreeMap<String, String>> {
    let mut literals = Vec::new();
    let mut names = Vec::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        let close = rest[open..].find('}')? + open;
        let literal = &rest[..open];
        if !literal.is_empty() {
            literals.push(literal);
        } else {
            literals.push("");
        }
        names.push(rest[open + 1..close].to_string());
        rest = &rest[close + 1..];
    }
    if names.is_empty() || !rest.is_empty() {
        literals.push(rest);
    }
    if names.is_empty() {
        return None;
    }

    let mut values = BTreeMap::new();
    let mut position = 0usize;
    for (index, name) in names.iter().enumerate() {
        let literal = literals.get(index).copied().unwrap_or("");
        if !filename[position..].starts_with(literal) {
            return None;
        }
        position += literal.len();
        let value = if index + 1 == names.len() {
            let trailing = literals.get(index + 1).copied().unwrap_or("");
            if trailing.is_empty() {
                &filename[position..]
            } else {
                let end = filename[position..].rfind(trailing)? + position;
                &filename[position..end]
            }
        } else {
            let next = literals.get(index + 1).copied().unwrap_or("");
            if next.is_empty() {
                return None;
            }
            let end = filename[position..].find(next)? + position;
            &filename[position..end]
        };
        if value.is_empty() {
            return None;
        }
        values.insert(name.clone(), value.trim().to_string());
        position += value.len();
    }
    if !literals.get(names.len()).copied().unwrap_or("").is_empty()
        && !filename[position..].starts_with(literals[names.len()])
    {
        return None;
    }
    Some(values)
}

fn arg_i64(invocation: &CommandInvocation, name: &str) -> Result<i64, CommandError> {
    invocation
        .args
        .get(name)
        .and_then(Value::as_i64)
        .ok_or_else(|| CommandError::InvalidArgs(format!("{name} must be an integer")))
}

fn command_error(error: lorebook_library_plugin::LibraryError) -> CommandError {
    CommandError::Handler(error.to_string())
}

pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(BuiltinsPlugin)
}
