//! Ordered, named reading lists persisted in plugin state.

use lorebook_plugin_sdk::{required_i64, required_str, GuestPlugin, Host, PluginError};
use serde_json::{json, Value};

const STATE_PREFIX: &str = "reading-list:";

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "reading-list"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![
            command("reading-list.add", "Add a book to a named list"),
            command("reading-list.remove", "Remove a book from a named list"),
            command("reading-list.list", "List a named reading list"),
            command("reading-list.move", "Move a book within a named list"),
            command("reading-list.clear", "Remove every book from a named list"),
        ]
    }

    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError> {
        let list = required_str(&args, "list")?;
        let key = state_key(&list)?;
        match command {
            "reading-list.add" => {
                let book = required_i64(&args, "book")?;
                let mut ids = read_list(host, &key)?;
                if !ids.contains(&book) {
                    ids.push(book);
                }
                write_list(host, &key, &ids)?;
                Ok(json!({"list": list, "books": ids}))
            }
            "reading-list.remove" => {
                let book = required_i64(&args, "book")?;
                let mut ids = read_list(host, &key)?;
                ids.retain(|id| *id != book);
                write_list(host, &key, &ids)?;
                Ok(json!({"list": list, "books": ids}))
            }
            "reading-list.list" => {
                let ids = read_list(host, &key)?;
                let mut books = Vec::new();
                for id in &ids {
                    let book = host.call("library.get", &json!({"id": id}))?;
                    books.push(json!({"id": id, "title": book.get("title").cloned().unwrap_or(Value::Null)}));
                }
                Ok(json!({"list": list, "books": books}))
            }
            "reading-list.move" => {
                let book = required_i64(&args, "book")?;
                let position = required_i64(&args, "position")?;
                let mut ids = read_list(host, &key)?;
                let Some(old) = ids.iter().position(|id| *id == book) else {
                    return Err(PluginError::InvalidArgs("book is not in the list".into()));
                };
                ids.remove(old);
                let position = position.clamp(0, ids.len() as i64) as usize;
                ids.insert(position, book);
                write_list(host, &key, &ids)?;
                Ok(json!({"list": list, "books": ids}))
            }
            "reading-list.clear" => {
                write_list(host, &key, &[])?;
                Ok(json!({"list": list, "books": []}))
            }
            other => Err(PluginError::InvalidArgs(format!("unknown command {other}"))),
        }
    }
}

fn command(name: &'static str, description: &'static str) -> lorebook_plugin_sdk::Command {
    lorebook_plugin_sdk::Command { name, description }
}

fn state_key(list: &str) -> Result<String, PluginError> {
    let list = list.trim();
    if list.is_empty() || list.len() > 128 {
        return Err(PluginError::InvalidArgs(
            "list must be 1..=128 characters".into(),
        ));
    }
    Ok(format!("{STATE_PREFIX}{list}"))
}

fn read_list(host: &mut dyn Host, key: &str) -> Result<Vec<i64>, PluginError> {
    let Some(text) = host.state_get(key)? else {
        return Ok(Vec::new());
    };
    serde_json::from_str(&text).map_err(|error| PluginError::State(error.to_string()))
}

fn write_list(host: &mut dyn Host, key: &str, ids: &[i64]) -> Result<(), PluginError> {
    let text = serde_json::to_string(ids).map_err(|error| PluginError::State(error.to_string()))?;
    host.state_set(key, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct FakeHost {
        state: HashMap<String, String>,
        calls: Vec<(String, Value)>,
    }

    impl Host for FakeHost {
        fn call(&mut self, name: &str, args: &Value) -> Result<Value, PluginError> {
            self.calls.push((name.to_owned(), args.clone()));
            Ok(json!({"id": args.get("id").cloned().unwrap_or(json!(1)), "title": "Book"}))
        }
        fn state_get(&mut self, key: &str) -> Result<Option<String>, PluginError> {
            Ok(self.state.get(key).cloned())
        }
        fn state_set(&mut self, key: &str, value: &str) -> Result<(), PluginError> {
            self.state.insert(key.to_owned(), value.to_owned());
            Ok(())
        }
        fn log(&mut self, _message: &str) {}
    }

    fn host() -> FakeHost {
        FakeHost {
            state: HashMap::new(),
            calls: Vec::new(),
        }
    }

    #[test]
    fn add_remove_and_move_preserve_order() {
        let mut host = host();
        Plugin::run(
            "reading-list.add",
            json!({"list": "tbr", "book": 1}),
            &mut host,
        )
        .unwrap();
        Plugin::run(
            "reading-list.add",
            json!({"list": "tbr", "book": 2}),
            &mut host,
        )
        .unwrap();
        let moved = Plugin::run(
            "reading-list.move",
            json!({"list": "tbr", "book": 2, "position": 0}),
            &mut host,
        )
        .unwrap();
        assert_eq!(moved["books"], json!([2, 1]));
        let removed = Plugin::run(
            "reading-list.remove",
            json!({"list": "tbr", "book": 2}),
            &mut host,
        )
        .unwrap();
        assert_eq!(removed["books"], json!([1]));
    }

    #[test]
    fn list_resolves_titles_and_rejects_empty_names() {
        let mut host = host();
        Plugin::run(
            "reading-list.add",
            json!({"list": "tbr", "book": 1}),
            &mut host,
        )
        .unwrap();
        let listed = Plugin::run("reading-list.list", json!({"list": "tbr"}), &mut host).unwrap();
        assert_eq!(listed["books"][0]["title"], json!("Book"));
        assert!(Plugin::run(
            "reading-list.add",
            json!({"list": " ", "book": 1}),
            &mut host
        )
        .is_err());
    }
}
