//! Count books per author and optionally store a text column.

use crate::{book_authors, book_id};
use lorebook_plugin_sdk::{
    optional_bool, required_array, required_str, GuestPlugin, Host, PluginError,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "author-book-count"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![
            command("author-book-count.count", "Count books per author"),
            command(
                "author-book-count.apply",
                "Store author counts in a text column",
            ),
        ]
    }

    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError> {
        match command {
            "author-book-count.count" => Ok(count(&args)?),
            "author-book-count.apply" => apply(&args, host),
            other => Err(PluginError::InvalidArgs(format!("unknown command {other}"))),
        }
    }
}

fn command(name: &'static str, description: &'static str) -> lorebook_plugin_sdk::Command {
    lorebook_plugin_sdk::Command { name, description }
}

pub fn count(args: &Value) -> Result<Value, PluginError> {
    let books = required_array(args, "books")?;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for book in books {
        for author in book_authors(book) {
            *counts.entry(author).or_default() += 1;
        }
    }
    let mut rows = counts
        .into_iter()
        .map(|(author, count)| json!({"author": author, "books": count}))
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        right["books"]
            .as_u64()
            .cmp(&left["books"].as_u64())
            .then_with(|| left["author"].as_str().cmp(&right["author"].as_str()))
    });
    Ok(json!({"authors": rows, "books": books.len()}))
}

fn apply(args: &Value, host: &mut dyn Host) -> Result<Value, PluginError> {
    let books = required_array(args, "books")?;
    let column = required_str(args, "column")?;
    if !optional_bool(args, "apply") {
        return Err(PluginError::InvalidArgs("apply must be true".into()));
    }
    let counts = count(args)?;
    let mut by_author = BTreeMap::new();
    for row in counts["authors"].as_array().into_iter().flatten() {
        by_author.insert(
            row["author"].as_str().unwrap_or_default().to_owned(),
            row["books"].as_u64().unwrap_or_default(),
        );
    }
    let mut written = 0;
    for book in books {
        let Some(id) = book_id(book) else { continue };
        let value = book_authors(book)
            .into_iter()
            .map(|author| {
                let count = by_author.get(&author).copied().unwrap_or_default();
                format!("{author} ({count})")
            })
            .collect::<Vec<_>>()
            .join(", ");
        host.call(
            "column.set",
            &json!({"book": id, "label": column, "value": value}),
        )?;
        written += 1;
    }
    Ok(json!({"written": written, "column": column}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_sorted_by_descending_book_count() {
        let result = count(&json!({"books": [
            {"id": 1, "authors": ["A", "B"]},
            {"id": 2, "authors": ["A"]},
            {"id": 3, "authors": ["C"]}
        ]}))
        .unwrap();
        assert_eq!(result["authors"][0], json!({"author": "A", "books": 2}));
        assert_eq!(result["books"], json!(3));
    }
}
