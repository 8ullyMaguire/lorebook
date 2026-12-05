//! Persist a yearly reading target and calculate finished books.

use lorebook_plugin_sdk::{required_array, required_i64, GuestPlugin, Host, PluginError};
use serde_json::{json, Value};

const PREFIX: &str = "reading-goal:";

pub struct Plugin;

impl GuestPlugin for Plugin {
    fn id() -> &'static str {
        "reading-goal"
    }

    fn commands() -> Vec<lorebook_plugin_sdk::Command> {
        vec![
            command("reading-goal.set", "Set a yearly finished-book target"),
            command(
                "reading-goal.progress",
                "Calculate progress from reading states",
            ),
        ]
    }

    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError> {
        match command {
            "reading-goal.set" => set(&args, host),
            "reading-goal.progress" => progress(&args, host),
            other => Err(PluginError::InvalidArgs(format!("unknown command {other}"))),
        }
    }
}

fn command(name: &'static str, description: &'static str) -> lorebook_plugin_sdk::Command {
    lorebook_plugin_sdk::Command { name, description }
}

fn key(args: &Value) -> Result<String, PluginError> {
    let year = required_i64(args, "year")?;
    if !(1900..=9999).contains(&year) {
        return Err(PluginError::InvalidArgs(
            "year is outside 1900..=9999".into(),
        ));
    }
    Ok(format!("{PREFIX}{year}"))
}

fn set(args: &Value, host: &mut dyn Host) -> Result<Value, PluginError> {
    let key = key(args)?;
    let target = required_i64(args, "target")?;
    if target <= 0 {
        return Err(PluginError::InvalidArgs("target must be positive".into()));
    }
    host.state_set(&key, &target.to_string())?;
    Ok(json!({"year": required_i64(args, "year")?, "target": target}))
}

fn progress(args: &Value, host: &mut dyn Host) -> Result<Value, PluginError> {
    let key = key(args)?;
    let target = host
        .state_get(&key)?
        .ok_or_else(|| PluginError::State("no target set for this year".into()))?
        .parse::<i64>()
        .map_err(|error| PluginError::State(error.to_string()))?;
    let states = required_array(args, "states")?;
    let finished = states
        .iter()
        .filter(|state| state.get("posFrac").and_then(Value::as_f64).unwrap_or(0.0) >= 0.99)
        .count() as i64;
    let remaining = (target - finished).max(0);
    let percent = if target == 0 {
        0.0
    } else {
        finished as f64 / target as f64 * 100.0
    };
    Ok(json!({
        "year": required_i64(args, "year")?,
        "target": target,
        "finished": finished,
        "remaining": remaining,
        "percent": percent
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct FakeHost(HashMap<String, String>);

    impl Host for FakeHost {
        fn call(&mut self, _name: &str, _args: &Value) -> Result<Value, PluginError> {
            Err(PluginError::Unsupported("not used".into()))
        }
        fn state_get(&mut self, key: &str) -> Result<Option<String>, PluginError> {
            Ok(self.0.get(key).cloned())
        }
        fn state_set(&mut self, key: &str, value: &str) -> Result<(), PluginError> {
            self.0.insert(key.to_owned(), value.to_owned());
            Ok(())
        }
        fn log(&mut self, _message: &str) {}
    }

    #[test]
    fn progress_counts_finished_states_and_clamps_remaining() {
        let mut host = FakeHost(HashMap::new());
        set(&json!({"year": 2026, "target": 2}), &mut host).unwrap();
        let result = progress(
            &json!({"year": 2026, "states": [{"posFrac": 1.0}, {"posFrac": 0.5}, {"posFrac": 0.99}]}),
            &mut host,
        )
        .unwrap();
        assert_eq!(result["finished"], json!(2));
        assert_eq!(result["remaining"], json!(0));
        assert_eq!(result["percent"], json!(100.0));
    }

    #[test]
    fn progress_requires_a_target() {
        let mut host = FakeHost(HashMap::new());
        assert!(progress(&json!({"year": 2026, "states": []}), &mut host).is_err());
    }
}
