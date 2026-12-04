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
use std::path::PathBuf;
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
