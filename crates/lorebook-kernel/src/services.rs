//! Core services that every Lorebook surface speaks through.
//!
//! These are ordinary values held by the kernel. They are not singletons and
//! they are not reachable through `static`; a plugin provides them through
//! [`crate::Context::provide`], and they disappear when that plugin unloads.
//!
//! The three services here are deliberately small:
//!
//! - [`CommandRegistry`] is the one way to perform an action.
//! - [`EventBus`] is the one way to observe one.
//! - [`ConfigStore`] is the one place a setting lives.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use thiserror::Error;

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// A command handed to a handler.
#[derive(Debug, Clone)]
pub struct CommandInvocation {
    /// JSON object with the command's named arguments.
    pub args: Value,
}

/// The handler half of a command.
pub type CommandHandler =
    Arc<dyn Fn(CommandInvocation) -> Result<Value, CommandError> + Send + Sync + 'static>;

/// A command's public shape. The UI, palette, keymap and CLI read this; they
/// never call a handler directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSpec {
    pub name: String,
    pub description: String,
    pub args: Vec<CommandArg>,
    /// Whether the command can be undone by the history service.
    pub undoable: bool,
    /// Capabilities a caller must hold; empty means no extra capability.
    pub permissions: Vec<String>,
}

impl CommandSpec {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            args: Vec::new(),
            undoable: false,
            permissions: Vec::new(),
        }
    }

    pub fn arg(mut self, name: impl Into<String>, required: bool) -> Self {
        self.args.push(CommandArg {
            name: name.into(),
            required,
            description: String::new(),
        });
        self
    }

    pub fn undoable(mut self) -> Self {
        self.undoable = true;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandArg {
    pub name: String,
    pub required: bool,
    pub description: String,
}

/// A command as listed by the registry. Deliberately omits the handler: a
/// palette or CLI needs to know what it can call, not how it is implemented.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInfo {
    pub name: String,
    pub description: String,
    pub args: Vec<CommandArg>,
    pub undoable: bool,
    pub permissions: Vec<String>,
}

impl From<&CommandSpec> for CommandInfo {
    fn from(spec: &CommandSpec) -> Self {
        Self {
            name: spec.name.clone(),
            description: spec.description.clone(),
            args: spec.args.clone(),
            undoable: spec.undoable,
            permissions: spec.permissions.clone(),
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CommandError {
    #[error("command not found: {0}")]
    NotFound(String),
    #[error("command already registered: {0}")]
    Duplicate(String),
    #[error("invalid arguments: {0}")]
    InvalidArgs(String),
    #[error("command handler failed: {0}")]
    Handler(String),
}

struct RegisteredCommand {
    spec: CommandSpec,
    handler: CommandHandler,
}

/// The command registry. It is a service, not a global; loading a second one is
/// legal and is how a test or a replacement surface can run in isolation.
#[derive(Default)]
pub struct CommandRegistry {
    commands: RwLock<BTreeMap<String, RegisteredCommand>>,
}

impl CommandRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<F>(&self, spec: CommandSpec, handler: F) -> Result<(), CommandError>
    where
        F: Fn(CommandInvocation) -> Result<Value, CommandError> + Send + Sync + 'static,
    {
        let name = spec.name.clone();
        let mut commands = self
            .commands
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if commands.contains_key(&name) {
            return Err(CommandError::Duplicate(name));
        }
        commands.insert(
            name,
            RegisteredCommand {
                spec,
                handler: Arc::new(handler),
            },
        );
        Ok(())
    }

    pub fn unregister(&self, name: &str) -> bool {
        self.commands
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(name)
            .is_some()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.commands
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(name)
    }

    pub fn list(&self) -> Vec<CommandInfo> {
        self.commands
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .map(|registered| CommandInfo::from(&registered.spec))
            .collect()
    }

    pub fn invoke(&self, name: &str, args: Value) -> Result<Value, CommandError> {
        let handler = {
            let commands = self
                .commands
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            commands
                .get(name)
                .map(|registered| registered.handler.clone())
                .ok_or_else(|| CommandError::NotFound(name.to_owned()))?
        };
        handler(CommandInvocation { args })
    }
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub name: String,
    pub payload: Value,
}

type EventHandler = Arc<dyn Fn(&Event) + Send + Sync + 'static>;

struct Listener {
    id: u64,
    event: String,
    handler: EventHandler,
}

/// A synchronous, in-process event bus. Delivery is best-effort: a panicking
/// listener is logged and does not stop the remaining listeners.
#[derive(Default)]
pub struct EventBus {
    listeners: RwLock<Vec<Listener>>,
    next_id: AtomicU64,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a listener and return its id. The id is the disposer handle;
    /// callers remove the listener with [`EventBus::off`].
    pub fn on<F>(&self, event: impl Into<String>, handler: F) -> u64
    where
        F: Fn(&Event) + Send + Sync + 'static,
    {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        self.listeners
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(Listener {
                id,
                event: event.into(),
                handler: Arc::new(handler),
            });
        id
    }

    pub fn off(&self, id: u64) -> bool {
        let mut listeners = self
            .listeners
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = listeners.len();
        listeners.retain(|listener| listener.id != id);
        listeners.len() != before
    }

    pub fn emit(&self, event: &str, payload: Value) {
        let event = Event {
            name: event.to_owned(),
            payload,
        };
        let handlers: Vec<EventHandler> = self
            .listeners
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|listener| listener.event == event.name)
            .map(|listener| listener.handler.clone())
            .collect();

        for handler in handlers {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(&event))).is_err() {
                tracing::error!(event = %event.name, "event listener panicked");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

/// Layered configuration: a plugin's defaults are below user-set values.
/// Defaults are removable; a plugin that unloads must not leave its defaults
/// behind, and the kernel gives it an effect to do exactly that.
#[derive(Default)]
pub struct ConfigStore {
    defaults: RwLock<BTreeMap<String, Value>>,
    values: RwLock<BTreeMap<String, Value>>,
}

impl ConfigStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_default(&self, key: impl Into<String>, value: Value) {
        self.defaults
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key.into(), value);
    }

    pub fn remove_default(&self, key: &str) -> bool {
        self.defaults
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(key)
            .is_some()
    }

    pub fn set(&self, key: impl Into<String>, value: Value) {
        self.values
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key.into(), value);
    }

    pub fn unset(&self, key: &str) -> bool {
        self.values
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(key)
            .is_some()
    }

    /// Value precedence: explicit value, then plugin default, then `None`.
    pub fn get(&self, key: &str) -> Option<Value> {
        if let Some(value) = self
            .values
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(key)
        {
            return Some(value.clone());
        }
        self.defaults
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(key)
            .cloned()
    }

    /// A merged snapshot, defaults first, explicit values overriding them.
    pub fn snapshot(&self) -> BTreeMap<String, Value> {
        let mut merged = self
            .defaults
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        merged.extend(
            self.values
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
        );
        merged
    }
}
