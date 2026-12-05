//! Report incomplete metadata without changing the library.

use crate::{book_authors, book_id, book_identifiers, book_title};
use lorebook_plugin_sdk::{required_array, required_i64, GuestPlugin, Host, PluginError};
use serde_json::{json, Value};

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "quality-check"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![
            lorebook_plugin_sdk::Command {
                name: "quality-check.book",
                description: "Check one book loaded through library.get",
            },
            lorebook_plugin_sdk::Command {
                name: "quality-check.books",
                description: "Check a supplied page of books",
            },
        ]
    }

    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError> {
        match command {
            "quality-check.book" => {
                let book = required_i64(&args, "book")?;
                let value = host.call("library.get", &json!({"id": book}))?;
                Ok(check_books(&[value]))
            }
            "quality-check.books" => {
                let books = required_array(&args, "books")?;
                Ok(check_books(books))
            }
            other => Err(PluginError::InvalidArgs(format!("unknown command {other}"))),
        }
    }
}

pub fn check_books(books: &[Value]) -> Value {
    let mut issues = Vec::new();
    for book in books {
        let id = book_id(book);
        let mut missing = Vec::new();
        if book_title(book).trim().is_empty() {
            missing.push("title");
        }
        if book_authors(book).is_empty() {
            missing.push("authors");
        }
        if !book
            .get("hasCover")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            missing.push("cover");
        }
        if book
            .get("languages")
            .and_then(Value::as_array)
            .map(Vec::is_empty)
            .unwrap_or(true)
        {
            missing.push("language");
        }
        if book
            .get("formats")
            .and_then(Value::as_array)
            .map(Vec::is_empty)
            .unwrap_or(true)
        {
            missing.push("format");
        }
        if !book_identifiers(book)
            .iter()
            .any(|(scheme, _)| scheme.eq_ignore_ascii_case("isbn"))
        {
            missing.push("isbn");
        }
        if !missing.is_empty() {
            issues.push(json!({"book": id, "missing": missing}));
        }
    }
    json!({"issues": issues, "checked": books.len(), "failed": issues.len()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_are_reported_per_book() {
        let result = check_books(&[
            json!({"id": 1, "title": "Complete", "authors": ["A"], "hasCover": true,
                   "languages": ["eng"], "formats": ["EPUB"],
                   "identifiers": [{"scheme": "isbn", "value": "9780441172719"}]}),
            json!({"id": 2, "title": "", "authors": [], "hasCover": false,
                   "languages": [], "formats": [], "identifiers": []}),
        ]);
        assert_eq!(result["checked"], json!(2));
        assert_eq!(result["failed"], json!(1));
        assert_eq!(result["issues"][0]["book"], json!(2));
        assert_eq!(
            result["issues"][0]["missing"],
            json!(["title", "authors", "cover", "language", "format", "isbn"])
        );
    }

    #[test]
    fn an_empty_page_is_a_successful_zero_check() {
        let result = check_books(&[]);
        assert_eq!(result["checked"], json!(0));
        assert_eq!(result["failed"], json!(0));
    }

    #[test]
    fn optional_book_id_is_not_required_for_a_page() {
        let result = check_books(&[json!({"title": "x"})]);
        assert_eq!(result["issues"][0]["book"], Value::Null);
    }
}
