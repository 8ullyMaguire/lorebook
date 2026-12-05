//! Find exact title/author and ISBN duplicates in a supplied book page.

use crate::{book_authors, book_id, book_identifiers, book_title, normalized};
use lorebook_plugin_sdk::{required_array, GuestPlugin, Host, PluginError};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "duplicate-audit"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![lorebook_plugin_sdk::Command {
            name: "duplicate-audit.scan",
            description: "Group exact title/author and ISBN duplicates",
        }]
    }

    fn run(command: &str, args: Value, _host: &mut dyn Host) -> Result<Value, PluginError> {
        if command != "duplicate-audit.scan" {
            return Err(PluginError::InvalidArgs(format!(
                "unknown command {command}"
            )));
        }
        scan(&args)
    }
}

pub fn scan(args: &Value) -> Result<Value, PluginError> {
    let books = required_array(args, "books")?;
    let mut by_title: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    let mut by_isbn: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for book in books {
        let Some(id) = book_id(book) else { continue };
        let authors = book_authors(book);
        let mut author_key = authors
            .iter()
            .map(|author| normalized(author))
            .collect::<Vec<_>>();
        author_key.sort();
        let key = format!("{}|{}", normalized(&book_title(book)), author_key.join("|"));
        by_title.entry(key).or_default().push(id);
        for (scheme, value) in book_identifiers(book) {
            if scheme.eq_ignore_ascii_case("isbn") {
                by_isbn.entry(value.replace('-', "")).or_default().push(id);
            }
        }
    }

    let mut groups = Vec::new();
    for (key, ids) in by_title {
        if ids.len() > 1 {
            groups.push(json!({"reason": "title+authors", "key": key, "books": ids}));
        }
    }
    for (key, ids) in by_isbn {
        if ids.len() > 1 {
            groups.push(json!({"reason": "isbn", "key": key, "books": ids}));
        }
    }
    Ok(json!({"groups": groups, "duplicate_groups": groups.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_title_author_and_isbn_duplicates_are_grouped() {
        let result = scan(&json!({"books": [
            {"id": 1, "title": "Dune", "authors": ["Frank Herbert"], "identifiers": []},
            {"id": 2, "title": " dune ", "authors": ["frank herbert"], "identifiers": [{"scheme": "isbn", "value": "9780441172719"}]},
            {"id": 3, "title": "Dune", "authors": ["Frank Herbert"], "identifiers": [{"scheme": "isbn", "value": "9780441172719"}]},
            {"id": 4, "title": "Other", "authors": ["Nobody"], "identifiers": []}
        ]}))
        .unwrap();
        assert_eq!(result["duplicate_groups"], json!(2));
        assert_eq!(result["groups"][0]["books"], json!([1, 2, 3]));
    }
}
