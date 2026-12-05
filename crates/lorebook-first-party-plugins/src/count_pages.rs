//! Count words in EPUB chapter HTML and estimate pages.

use crate::{text_from_html, word_count};
use lorebook_plugin_sdk::{
    optional_i64, optional_str, required_i64, GuestPlugin, Host, PluginError,
};
use serde_json::{json, Value};

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "count-pages"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![lorebook_plugin_sdk::Command {
            name: "count-pages.estimate",
            description: "Count chapter words and estimate pages for one book",
        }]
    }

    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError> {
        if command != "count-pages.estimate" {
            return Err(PluginError::InvalidArgs(format!(
                "unknown command {command}"
            )));
        }
        estimate(&args, host)
    }
}

pub fn estimate(args: &Value, host: &mut dyn Host) -> Result<Value, PluginError> {
    let book = required_i64(args, "book")?;
    let words_per_page = optional_i64(args, "wordsPerPage").unwrap_or(250).max(1);
    let chapters = host.call("book.chapters", &json!({"book": book}))?;
    let chapters = chapters
        .as_array()
        .ok_or_else(|| PluginError::Host("book.chapters did not return an array".into()))?;
    let words: usize = chapters
        .iter()
        .filter_map(|chapter| chapter.get("html").and_then(Value::as_str))
        .map(text_from_html)
        .map(|text| word_count(&text))
        .sum();
    let pages = ((words as i64) + words_per_page - 1) / words_per_page;
    let stored = if let Some(column) = optional_str(args, "column") {
        host.call(
            "column.set",
            &json!({"book": book, "label": column, "value": pages}),
        )?;
        true
    } else {
        false
    };
    Ok(json!({
        "book": book,
        "chapters": chapters.len(),
        "words": words,
        "pages": pages,
        "wordsPerPage": words_per_page,
        "stored": stored
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lorebook_plugin_sdk::Host;
    use serde_json::json;

    struct FakeHost {
        calls: Vec<(String, Value)>,
    }

    impl Host for FakeHost {
        fn call(&mut self, name: &str, args: &Value) -> Result<Value, PluginError> {
            self.calls.push((name.to_owned(), args.clone()));
            Ok(json!([
                {"html": "<p>one two</p>"},
                {"html": "<p>three</p>"}
            ]))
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
    fn words_and_pages_are_derived_from_chapter_html() {
        let mut host = FakeHost { calls: Vec::new() };
        let result = estimate(&json!({"book": 7, "wordsPerPage": 2}), &mut host).unwrap();
        assert_eq!(result["words"], json!(3));
        assert_eq!(result["pages"], json!(2));
        assert_eq!(host.calls[0].0, "book.chapters");
    }

    #[test]
    fn a_column_is_written_only_when_requested() {
        let mut host = FakeHost { calls: Vec::new() };
        let result = estimate(&json!({"book": 7, "column": "#pages"}), &mut host).unwrap();
        assert_eq!(result["stored"], json!(true));
        assert_eq!(host.calls[1].0, "column.set");
    }
}
