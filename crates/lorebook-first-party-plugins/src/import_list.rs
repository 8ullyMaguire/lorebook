//! Resolve a list of identifiers through one metadata provider.

use lorebook_plugin_sdk::{
    optional_i64, optional_str, required_array, GuestPlugin, Host, PluginError,
};
use serde_json::{json, Value};

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "import-list"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![lorebook_plugin_sdk::Command {
            name: "import-list.resolve",
            description: "Resolve identifiers through a metadata provider",
        }]
    }

    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError> {
        if command != "import-list.resolve" {
            return Err(PluginError::InvalidArgs(format!(
                "unknown command {command}"
            )));
        }
        resolve(&args, host)
    }
}

pub fn resolve(args: &Value, host: &mut dyn Host) -> Result<Value, PluginError> {
    let identifiers = required_array(args, "identifiers")?;
    let provider = optional_str(args, "provider").unwrap_or_else(|| "openlibrary".into());
    let limit = optional_i64(args, "limit").unwrap_or(5).clamp(1, 50);
    let mut results = Vec::new();
    for identifier in identifiers {
        let query = identifier
            .as_str()
            .ok_or_else(|| PluginError::InvalidArgs("identifiers must contain strings".into()))?;
        match host.call(
            "metadata.search",
            &json!({"provider": provider, "query": query}),
        ) {
            Ok(value) => results
                .push(json!({"identifier": query, "suggestions": value["suggestions"].clone()})),
            Err(error) => results.push(json!({"identifier": query, "error": error.to_string()})),
        }
    }
    Ok(json!({"provider": provider, "limit": limit, "results": results}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct FakeHost;

    impl Host for FakeHost {
        fn call(&mut self, name: &str, args: &Value) -> Result<Value, PluginError> {
            assert_eq!(name, "metadata.search");
            assert_eq!(args["provider"], json!("openlibrary"));
            Ok(json!({"suggestions": [{"title": "A"}]}))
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
    fn every_identifier_is_resolved_without_writing_a_book() {
        let result = resolve(&json!({"identifiers": ["9780441172719"]}), &mut FakeHost).unwrap();
        assert_eq!(result["results"][0]["suggestions"][0]["title"], json!("A"));
    }
}
