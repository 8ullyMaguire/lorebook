//! Audit and optionally renumber series indices.

use crate::{book_id, book_title};
use lorebook_plugin_sdk::{optional_bool, required_array, GuestPlugin, Host, PluginError};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "manage-series"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![
            command(
                "manage-series.audit",
                "Audit missing and duplicate series indices",
            ),
            command(
                "manage-series.apply",
                "Renumber a series after an explicit apply",
            ),
        ]
    }

    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError> {
        match command {
            "manage-series.audit" => audit(&args),
            "manage-series.apply" => apply(&args, host),
            other => Err(PluginError::InvalidArgs(format!("unknown command {other}"))),
        }
    }
}

fn command(name: &'static str, description: &'static str) -> lorebook_plugin_sdk::Command {
    lorebook_plugin_sdk::Command { name, description }
}

fn series_books(args: &Value) -> Result<BTreeMap<String, Vec<Value>>, PluginError> {
    let books = required_array(args, "books")?;
    let mut grouped = BTreeMap::new();
    for book in books {
        let Some(series) = book.get("series").and_then(Value::as_str) else {
            continue;
        };
        if series.trim().is_empty() {
            continue;
        }
        grouped
            .entry(series.to_owned())
            .or_insert_with(Vec::new)
            .push(book.clone());
    }
    Ok(grouped)
}

pub fn audit(args: &Value) -> Result<Value, PluginError> {
    let grouped = series_books(args)?;
    let mut issues = Vec::new();
    for (series, books) in grouped {
        let mut seen = BTreeMap::new();
        for book in &books {
            let index = book
                .get("seriesIndex")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let id = book_id(book);
            if index <= 0.0 {
                issues.push(json!({"series": series, "book": id, "reason": "missing index"}));
            }
            if index > 0.0 {
                seen.entry(index.to_string())
                    .or_insert_with(Vec::new)
                    .push(id);
            }
        }
        for (index, ids) in seen {
            if ids.len() > 1 {
                issues.push(json!({"series": series, "index": index, "books": ids, "reason": "duplicate index"}));
            }
        }
    }
    Ok(json!({"issues": issues, "failed": issues.len()}))
}

fn apply(args: &Value, host: &mut dyn Host) -> Result<Value, PluginError> {
    if !optional_bool(args, "apply") {
        return Err(PluginError::InvalidArgs("apply must be true".into()));
    }
    let grouped = series_books(args)?;
    let mut updated = Vec::new();
    for (series, mut books) in grouped {
        books.sort_by_key(book_title);
        for (position, book) in books.into_iter().enumerate() {
            let Some(id) = book_id(&book) else { continue };
            let index = position as f64 + 1.0;
            host.call(
                "book.update",
                &json!({"id": id, "edit": {"seriesIndex": index}}),
            )?;
            updated.push(json!({"series": series, "book": id, "seriesIndex": index}));
        }
    }
    Ok(json!({"updated": updated, "count": updated.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_duplicate_indices_are_reported() {
        let result = audit(&json!({"books": [
            {"id": 1, "series": "S", "seriesIndex": 1.0},
            {"id": 2, "series": "S", "seriesIndex": 1.0},
            {"id": 3, "series": "S", "seriesIndex": 0.0}
        ]}))
        .unwrap();
        assert_eq!(result["failed"], json!(2));
        assert_eq!(result["issues"][0]["reason"], json!("missing index"));
    }
}
