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
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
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

    pub fn permission(mut self, permission: impl Into<String>) -> Self {
        self.permissions.push(permission.into());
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
    #[error("permission denied for {command}: needs {permission}")]
    Denied { command: String, permission: String },
}

struct RegisteredCommand {
    spec: CommandSpec,
    handler: CommandHandler,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandHistoryEntry {
    pub name: String,
    pub at_ms: u64,
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub args: Value,
}

/// The command registry. It is a service, not a global; loading a second one is
/// legal and is how a test or a replacement surface can run in isolation.
#[derive(Default)]
pub struct CommandRegistry {
    commands: RwLock<BTreeMap<String, RegisteredCommand>>,
    history: Mutex<Vec<CommandHistoryEntry>>,
    history_file: Option<PathBuf>,
}

impl CommandRegistry {
    pub fn new() -> Self {
        match std::env::var_os("LOREBOOK_COMMAND_HISTORY") {
            Some(path) => Self::with_history_file(PathBuf::from(path)),
            None => Self::default(),
        }
    }

    pub fn with_history_file(path: PathBuf) -> Self {
        let history = std::fs::read_to_string(&path)
            .ok()
            .map(|text| {
                text.lines()
                    .filter_map(|line| serde_json::from_str(line).ok())
                    .collect::<Vec<CommandHistoryEntry>>()
            })
            .unwrap_or_default();
        Self {
            history: Mutex::new(history),
            history_file: Some(path),
            ..Self::default()
        }
    }

    pub fn history(&self, limit: usize) -> Vec<CommandHistoryEntry> {
        let history = self
            .history
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let start = history.len().saturating_sub(limit.min(200));
        history[start..].to_vec()
    }

    fn record(&self, name: &str, args: &Value, result: &Result<Value, CommandError>) {
        let entry = CommandHistoryEntry {
            name: name.to_string(),
            at_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_millis() as u64)
                .unwrap_or_default(),
            ok: result.is_ok(),
            error: result.as_ref().err().map(ToString::to_string),
            args: args.clone(),
        };
        {
            let mut history = self
                .history
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            history.push(entry.clone());
            let excess = history.len().saturating_sub(200);
            if excess > 0 {
                history.drain(0..excess);
            }
        }
        if let Some(path) = &self.history_file {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                use std::io::Write;
                if let Ok(line) = serde_json::to_string(&entry) {
                    let _ = writeln!(file, "{line}");
                }
            }
        }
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
        self.invoke_as(name, args, None)
    }

    /// Invoke with the caller's granted permissions. `None` is the desktop's
    /// trusted surface and bypasses the check; a server passes `Some(&[])` and
    /// must hold every permission the spec declares.
    pub fn invoke_as(
        &self,
        name: &str,
        args: Value,
        granted: Option<&[String]>,
    ) -> Result<Value, CommandError> {
        let handler = {
            let commands = self
                .commands
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let registered = commands
                .get(name)
                .ok_or_else(|| CommandError::NotFound(name.to_owned()))?;
            if let Some(granted) = granted {
                if let Some(required) = registered
                    .spec
                    .permissions
                    .iter()
                    .find(|permission| !granted.contains(permission))
                {
                    return Err(CommandError::Denied {
                        command: name.to_owned(),
                        permission: required.clone(),
                    });
                }
            }
            registered.handler.clone()
        };
        let result = handler(CommandInvocation { args: args.clone() });
        self.record(name, &args, &result);
        result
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
