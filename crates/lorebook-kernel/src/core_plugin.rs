//! The core plugin: the first plugin the kernel loads, and the one that proves
//! the kernel is not a special case for the application's own code.
//!
//! It provides the three services every other plugin composes with:
//! `commands`, `events` and `config`. It has no dependencies and no domain
//! logic. A replacement core plugin could provide the same three services and
//! the rest of the application would keep working.

use crate::services::{CommandRegistry, CommandSpec, ConfigStore, EventBus};
use crate::{Context, KernelError, Plugin};
use serde_json::json;

/// The built-in core plugin.
#[derive(Debug, Default, Clone, Copy)]
pub struct CorePlugin;

impl Plugin for CorePlugin {
    fn name(&self) -> &'static str {
        "lorebook.core"
    }

    fn provides(&self) -> &'static [crate::ServiceName] {
        &["commands", "events", "config"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        ctx.provide("commands", CommandRegistry::new())?;
        let commands = ctx.require::<CommandRegistry>("commands")?;

        commands.register(
            CommandSpec::new("core.ping", "Check that the command surface is alive"),
            |_invocation| Ok(json!({"pong": true})),
        )?;

        let commands_for_list = commands.clone();
        commands.register(
            CommandSpec::new("core.commands", "List every registered command"),
            move |_invocation| Ok(json!(commands_for_list.list())),
        )?;

        let commands_for_history = commands.clone();
        commands.register(
            CommandSpec::new("core.history", "Recent command invocations").arg("limit", false),
            move |invocation| {
                let limit = invocation
                    .args
                    .get("limit")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(50) as usize;
                Ok(json!(commands_for_history.history(limit)))
            },
        )?;

        let commands_for_replay = commands.clone();
        commands.register(
            CommandSpec::new("core.replay", "Replay the last successful command")
                .arg("name", false),
            move |invocation| {
                let requested = invocation
                    .args
                    .get("name")
                    .and_then(serde_json::Value::as_str);
                let history = commands_for_replay.history(50);
                let entry = history
                    .iter()
                    .rev()
                    .find(|entry| {
                        entry.ok
                            && entry.name != "core.replay"
                            && requested.is_none_or(|name| entry.name == name)
                    })
                    .ok_or_else(|| crate::CommandError::Handler("nothing to replay".into()))?;
                let (name, args) = (entry.name.clone(), entry.args.clone());
                commands_for_replay.invoke(&name, args)
            },
        )?;

        ctx.provide("events", EventBus::new())?;
        ctx.provide("config", ConfigStore::new())?;
        Ok(())
    }
}
