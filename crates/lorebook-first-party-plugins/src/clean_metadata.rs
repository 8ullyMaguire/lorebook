//! Preview and apply whitespace/empty-value cleanup to book metadata.

use crate::{book_authors, book_id, book_title, clean_text};
use lorebook_plugin_sdk::{optional_bool, required_i64, GuestPlugin, Host, PluginError};
use serde_json::{json, Value};

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "clean-metadata"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![
            command(
                "clean-metadata.preview",
                "Preview metadata cleanup for one book",
            ),
            command(
                "clean-metadata.apply",
                "Apply metadata cleanup for one book",
            ),
        ]
    }

    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError> {
        let book = required_i64(&args, "book")?;
        let current = host.call("library.get", &json!({"id": book}))?;
        let edit = clean_edit(&current);
        let changes = edit
            .as_object()
            .map(|object| object.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        if command == "clean-metadata.preview" {
            return Ok(json!({"book": book, "changes": changes, "edit": edit, "applied": false}));
        }
        if command != "clean-metadata.apply" {
            return Err(PluginError::InvalidArgs(format!(
                "unknown command {command}"
            )));
        }
        if !optional_bool(&args, "apply") {
            return Err(PluginError::InvalidArgs(
                "apply must be true for the apply command".into(),
            ));
        }
        if changes.is_empty() {
            return Ok(json!({"book": book, "changes": [], "edit": {}, "applied": false}));
        }
        let mut edit = edit;
        if let Some(modified) = current.get("lastModified").and_then(Value::as_str) {
            edit["expectedModified"] = json!(modified);
        }
        host.call("book.update", &json!({"id": book, "edit": edit}))?;
        Ok(json!({"book": book, "changes": changes, "edit": edit, "applied": true}))
    }
}

fn command(name: &'static str, description: &'static str) -> lorebook_plugin_sdk::Command {
    lorebook_plugin_sdk::Command { name, description }
}

pub fn clean_edit(book: &Value) -> Value {
    let mut edit = json!({});
    let title = clean_text(&book_title(book));
    if title != book_title(book) {
        edit["title"] = json!(title);
    }
    let authors = book_authors(book)
        .into_iter()
        .map(|author| clean_text(&author))
        .filter(|author| !author.is_empty())
        .collect::<Vec<_>>();
    if authors != book_authors(book) {
        edit["authors"] = json!(authors);
    }
    for field in ["publisher", "series"] {
        let current = book.get(field).and_then(Value::as_str).unwrap_or_default();
        let cleaned = clean_text(current);
        if cleaned != current {
            edit[field] = json!(cleaned);
        }
    }
    let _ = book_id(book);
    edit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_only_reports_changed_fields() {
        let edit = clean_edit(&json!({
            "id": 1,
            "title": "  A   Book ",
            "authors": [" Author ", ""],
            "publisher": " Press ",
            "series": "Series"
        }));
        assert_eq!(edit["title"], json!("A Book"));
        assert_eq!(edit["authors"], json!(["Author"]));
        assert_eq!(edit["publisher"], json!("Press"));
        assert!(edit.get("series").is_none());
    }

    #[test]
    fn a_clean_book_has_an_empty_edit() {
        assert_eq!(
            clean_edit(&json!({"title": "A", "authors": ["B"]})),
            json!({})
        );
    }
}
