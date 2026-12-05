//! Extract checksum-valid ISBNs from chapter text and optionally merge one.

use crate::{book_identifiers, isbn_candidates, text_from_html};
use lorebook_plugin_sdk::{optional_bool, required_i64, GuestPlugin, Host, PluginError};
use serde_json::{json, Value};

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "extract-isbn"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![lorebook_plugin_sdk::Command {
            name: "extract-isbn.scan",
            description: "Extract ISBNs from a book's chapters and optionally merge one",
        }]
    }

    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError> {
        if command != "extract-isbn.scan" {
            return Err(PluginError::InvalidArgs(format!(
                "unknown command {command}"
            )));
        }
        scan(&args, host)
    }
}

pub fn scan(args: &Value, host: &mut dyn Host) -> Result<Value, PluginError> {
    let book = required_i64(args, "book")?;
    let chapters = host.call("book.chapters", &json!({"book": book}))?;
    let chapters = chapters
        .as_array()
        .ok_or_else(|| PluginError::Host("book.chapters did not return an array".into()))?;
    let text = chapters
        .iter()
        .filter_map(|chapter| chapter.get("html").and_then(Value::as_str))
        .map(text_from_html)
        .collect::<Vec<_>>()
        .join(" ");
    let candidates = isbn_candidates(&text);
    let apply = optional_bool(args, "apply");
    let mut applied = false;
    if apply {
        let Some(isbn) = candidates.first() else {
            return Ok(json!({"book": book, "candidates": [], "applied": false}));
        };
        let current = host.call("library.get", &json!({"id": book}))?;
        let mut identifiers = book_identifiers(&current)
            .into_iter()
            .filter(|(scheme, _)| !scheme.eq_ignore_ascii_case("isbn"))
            .collect::<Vec<_>>();
        identifiers.push(("isbn".into(), isbn.clone()));
        let mut edit = json!({"identifiers": identifiers
            .into_iter()
            .map(|(scheme, value)| json!({"scheme": scheme, "value": value}))
            .collect::<Vec<_>>()});
        if let Some(modified) = current.get("lastModified").and_then(Value::as_str) {
            edit["expectedModified"] = json!(modified);
        }
        host.call("book.update", &json!({"id": book, "edit": edit}))?;
        applied = true;
    }
    Ok(json!({"book": book, "candidates": candidates, "applied": applied}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct FakeHost {
        calls: Vec<(String, Value)>,
    }

    impl Host for FakeHost {
        fn call(&mut self, name: &str, args: &Value) -> Result<Value, PluginError> {
            self.calls.push((name.to_owned(), args.clone()));
            match name {
                "book.chapters" => Ok(json!([{"html": "<p>ISBN 978-0-441-17271-9</p>"}])),
                "library.get" => {
                    Ok(json!({"id": 1, "identifiers": [{"scheme": "goodreads", "value": "1"}]}))
                }
                "book.update" => Ok(json!({"id": 1})),
                other => Err(PluginError::Host(other.into())),
            }
        }
        fn state_get(&mut self, _key: &str) -> Result<Option<String>, PluginError> {
            Ok(None)
        }
        fn state_set(&mut self, _key: &str, _value: &str) -> Result<(), PluginError> {
            Ok(())
        }
        fn log(&mut self, _message: &str) {}
    }

    #[test]
    fn scan_returns_candidates_without_writing_by_default() {
        let mut host = FakeHost { calls: Vec::new() };
        let result = scan(&json!({"book": 1}), &mut host).unwrap();
        assert_eq!(result["candidates"], json!(["9780441172719"]));
        assert_eq!(result["applied"], json!(false));
        assert_eq!(host.calls.len(), 1);
    }

    #[test]
    fn apply_preserves_other_identifier_schemes() {
        let mut host = FakeHost { calls: Vec::new() };
        let result = scan(&json!({"book": 1, "apply": true}), &mut host).unwrap();
        assert_eq!(result["applied"], json!(true));
        let edit = &host.calls[2].1["edit"];
        assert_eq!(
            edit["identifiers"],
            json!([
                {"scheme": "goodreads", "value": "1"},
                {"scheme": "isbn", "value": "9780441172719"}
            ])
        );
    }
}
