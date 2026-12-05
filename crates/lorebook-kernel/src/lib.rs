//! Plugin kernel for Lorebook.
//!
//! This crate is intentionally small and UI-free. It provides the runtime that
//! makes "everything is a plugin" true: services, effects, dependency-driven
//! activation, and a core plugin that is itself loaded through the same API a
//! future WASM or native plugin will use.
//!
//! # The two composability properties
//!
//! **Temporal composability.** A plugin registers effects through
//! [`Context::effect`]. The kernel keeps every disposer in the plugin's scope
//! and runs them in reverse order when the plugin is unloaded. A failed
//! `apply` also runs the effects it managed to register, so a plugin that
//! fails halfway leaves nothing behind.
//!
//! **Spatial composability.** A plugin declares the services it needs in
//! [`Plugin::dependencies`] and the services it will provide in
//! [`Plugin::provides`]. The kernel activates a plugin only when all of its
//! dependencies exist. Removing a provider first deactivates every dependent,
//! deepest first, so a dependent's effects are reverted before the service it
//! was using disappears.
//!
//! # What the kernel does not do
//!
//! It does not load dylibs, sandbox code, or know about Calibre. Built-in
//! plugins are compiled in; third-party plugins are a separate WASM host
//! (roadmap R5). The kernel is deliberately the smallest thing that can make
//! both kinds look the same to the rest of the application.

pub mod core_plugin;
pub mod services;

pub use core_plugin::CorePlugin;
pub use services::{
    CommandArg, CommandError, CommandHandler, CommandInfo, CommandInvocation, CommandRegistry,
    CommandSpec, ConfigStore, Event, EventBus,
};

use std::any::{type_name, Any};
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};
use thiserror::Error;

/// The name a service is published under. Names are static on purpose: they
/// are part of a plugin's declared contract, not a runtime string a plugin can
/// forge after the fact.
pub type ServiceName = &'static str;

/// A registration that knows how to undo itself.
pub type Effect = Box<dyn FnOnce() + Send + 'static>;

#[derive(Debug, Error)]
pub enum KernelError {
    #[error("a plugin named `{0}` is already loaded")]
    DuplicatePlugin(&'static str),
    #[error("no plugin named `{0}` is loaded")]
    UnknownPlugin(&'static str),
    #[error("no plugin named `{0}` is loaded")]
    UnknownPluginName(String),
    #[error("service `{name}` is already provided")]
    DuplicateService { name: &'static str },
    #[error("service `{name}` has a different type than requested (expected `{expected}`)")]
    ServiceTypeMismatch {
        name: &'static str,
        expected: &'static str,
    },
    #[error("plugin `{plugin}` requires service `{service}`, which is not available")]
    MissingDependency {
        plugin: &'static str,
        service: &'static str,
    },
    #[error("service `{name}` is not provided")]
    MissingService { name: &'static str },
    #[error("plugin `{plugin}` tried to provide undeclared service `{name}`")]
    UndeclaredService {
        plugin: &'static str,
        name: &'static str,
    },
    #[error("dependency cycle: {0:?}")]
    DependencyCycle(Vec<&'static str>),
    #[error("plugin `{plugin}` failed: {message}")]
    PluginFailed {
        plugin: &'static str,
        message: String,
    },
    #[error(transparent)]
    Command(#[from] CommandError),
}

/// A plugin is a value with a name, a dependency contract and an `apply`
/// function. `apply` is where it publishes services and registers effects; it
/// runs only when the kernel has satisfied every dependency.
pub trait Plugin: Send + Sync + 'static {
    fn name(&self) -> &'static str;

    /// Services this plugin needs before it can apply.
    fn dependencies(&self) -> &'static [ServiceName] {
        &[]
    }

    /// Services this plugin will publish. The kernel uses this for duplicate
    /// detection and cycle detection before `apply` runs. A plugin may not
    /// provide a service it did not declare.
    fn provides(&self) -> &'static [ServiceName] {
        &[]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PluginState {
    Loaded,
    Activating,
    Active,
    Deactivating,
    Failed,
}

struct Record {
    plugin: Arc<dyn Plugin>,
    state: PluginState,
    effects: Vec<Effect>,
    provided: Vec<ServiceName>,
    error: Option<String>,
}

struct ServiceEntry {
    provider: &'static str,
    value: Arc<dyn Any + Send + Sync>,
}

#[derive(Default)]
struct State {
    plugins: BTreeMap<&'static str, Record>,
    services: BTreeMap<ServiceName, ServiceEntry>,
}

#[derive(Default)]
struct Pending {
    services: BTreeMap<ServiceName, Arc<dyn Any + Send + Sync>>,
    effects: Vec<Effect>,
}

fn lock_state(state: &Arc<Mutex<State>>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_pending(pending: &Mutex<Pending>) -> MutexGuard<'_, Pending> {
    pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The runtime. It owns no domain logic; it only knows how to load, activate,
/// deactivate and unload plugins.
#[derive(Clone, Default)]
pub struct Kernel {
    state: Arc<Mutex<State>>,
}

impl Kernel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load a plugin. If its dependencies are already present it activates
    /// immediately; otherwise it waits in `Loaded` state until a provider
    /// appears.
    pub fn load(&self, plugin: Arc<dyn Plugin>) -> Result<(), KernelError> {
        let name = plugin.name();
        {
            let mut state = lock_state(&self.state);
            if state.plugins.contains_key(name) {
                return Err(KernelError::DuplicatePlugin(name));
            }
            state.plugins.insert(
                name,
                Record {
                    plugin,
                    state: PluginState::Loaded,
                    effects: Vec::new(),
                    provided: Vec::new(),
                    error: None,
                },
            );
        }

        let result = self.reconcile();
        if let Err(error) = &result {
            // A plugin that never activated, or that failed to apply, is not
            // useful to keep around. Remove it so a corrected plugin can be
            // loaded under the same name. A plugin that did activate is left
            // for `unload`, because removing it here would orphan its effects.
            let mut state = lock_state(&self.state);
            let removable = state
                .plugins
                .get(name)
                .map(|record| matches!(record.state, PluginState::Loaded | PluginState::Failed))
                .unwrap_or(false);
            if removable {
                state.plugins.remove(name);
            }
            tracing::error!(plugin = name, error = %error, "plugin load failed");
        }
        result
    }

    /// Unload a plugin and every plugin that depends on its services. Effects
    /// run deepest-first, in reverse registration order. The kernel remains
    /// alive; no restart is needed.
    pub fn unload(&self, name: &'static str) -> Result<(), KernelError> {
        {
            let state = lock_state(&self.state);
            if !state.plugins.contains_key(name) {
                return Err(KernelError::UnknownPlugin(name));
            }
        }

        self.deactivate_tree(name)?;

        {
            let mut state = lock_state(&self.state);
            state.plugins.remove(name);
        }
        self.reconcile()
    }

    /// Unload a plugin whose name is only known at runtime. The kernel stores
    /// static keys internally, so this resolves the existing key first and
    /// keeps the original `unload` contract unchanged.
    pub fn unload_name(&self, name: &str) -> Result<(), KernelError> {
        let key = lock_state(&self.state)
            .plugins
            .keys()
            .find(|plugin| **plugin == name)
            .copied()
            .ok_or_else(|| KernelError::UnknownPluginName(name.to_owned()))?;
        self.unload(key)
    }

    pub fn is_active(&self, name: &str) -> bool {
        lock_state(&self.state)
            .plugins
            .get(name)
            .map(|record| record.state == PluginState::Active)
            .unwrap_or(false)
    }

    pub fn plugin_names(&self) -> Vec<&'static str> {
        lock_state(&self.state).plugins.keys().copied().collect()
    }

    pub fn service_names(&self) -> Vec<&'static str> {
        lock_state(&self.state).services.keys().copied().collect()
    }

    pub fn service<T: Any + Send + Sync>(&self, name: ServiceName) -> Option<Arc<T>> {
        let state = lock_state(&self.state);
        let entry = state.services.get(name)?;
        entry.value.clone().downcast::<T>().ok()
    }

    pub fn require_service<T: Any + Send + Sync>(
        &self,
        name: ServiceName,
    ) -> Result<Arc<T>, KernelError> {
        let state = lock_state(&self.state);
        let entry = state
            .services
            .get(name)
            .ok_or(KernelError::MissingService { name })?;
        entry
            .value
            .clone()
            .downcast::<T>()
            .map_err(|_| KernelError::ServiceTypeMismatch {
                name,
                expected: type_name::<T>(),
            })
    }

    // -----------------------------------------------------------------------
    // Activation
    // -----------------------------------------------------------------------

    fn activate(&self, name: &'static str) -> Result<(), KernelError> {
        let (plugin, declared) = {
            let mut state = lock_state(&self.state);
            let record = state
                .plugins
                .get_mut(name)
                .ok_or(KernelError::UnknownPlugin(name))?;
            if record.state != PluginState::Loaded {
                return Ok(());
            }
            record.state = PluginState::Activating;
            (record.plugin.clone(), record.plugin.provides())
        };

        let ctx = Context::new(self.state.clone(), name, declared);
        let apply_result = plugin.apply(&ctx);
        let pending = ctx.take_pending();

        match apply_result {
            Ok(()) => self.commit_activation(name, pending),
            Err(error) => {
                self.revert_effects(name, pending.effects);
                let mut state = lock_state(&self.state);
                if let Some(record) = state.plugins.get_mut(name) {
                    record.state = PluginState::Failed;
                    record.error = Some(error.to_string());
                }
                Err(error)
            }
        }
    }

    fn commit_activation(&self, name: &'static str, pending: Pending) -> Result<(), KernelError> {
        let mut state = lock_state(&self.state);
        if let Some(conflict) = pending
            .services
            .keys()
            .find(|service| state.services.contains_key(**service))
            .copied()
        {
            drop(state);
            self.revert_effects(name, pending.effects);
            let mut state = lock_state(&self.state);
            if let Some(record) = state.plugins.get_mut(name) {
                record.state = PluginState::Failed;
                record.error = Some(format!("service `{conflict}` is already provided"));
            }
            return Err(KernelError::DuplicateService { name: conflict });
        }

        let provided: Vec<ServiceName> = pending.services.keys().copied().collect();
        for (service, value) in pending.services {
            state.services.insert(
                service,
                ServiceEntry {
                    provider: name,
                    value,
                },
            );
        }

        let record = state
            .plugins
            .get_mut(name)
            .ok_or(KernelError::UnknownPlugin(name))?;
        record.provided = provided;
        record.effects = pending.effects;
        record.state = PluginState::Active;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Deactivation
    // -----------------------------------------------------------------------

    /// Deactivate `name` after deactivating every plugin that depends on a
    /// service it provides. This is the spatial half of the contract: a
    /// dependent is never left holding a service that is about to disappear.
    fn deactivate_tree(&self, name: &'static str) -> Result<(), KernelError> {
        loop {
            let dependent = {
                let state = lock_state(&self.state);
                let provided: Vec<ServiceName> = state
                    .services
                    .iter()
                    .filter(|(_, entry)| entry.provider == name)
                    .map(|(service, _)| *service)
                    .collect();

                if provided.is_empty() {
                    None
                } else {
                    state.plugins.iter().find_map(|(plugin_name, record)| {
                        if *plugin_name == name || record.state != PluginState::Active {
                            return None;
                        }
                        let depends = record
                            .plugin
                            .dependencies()
                            .iter()
                            .any(|dependency| provided.contains(dependency));
                        depends.then_some(*plugin_name)
                    })
                }
            };

            match dependent {
                Some(dependent) => self.deactivate_tree(dependent)?,
                None => break,
            }
        }

        self.deactivate(name)
    }

    fn deactivate(&self, name: &'static str) -> Result<(), KernelError> {
        let (effects, provided) = {
            let mut state = lock_state(&self.state);
            let record = match state.plugins.get_mut(name) {
                Some(record) => record,
                None => return Ok(()),
            };
            if record.state != PluginState::Active {
                return Ok(());
            }
            record.state = PluginState::Deactivating;
            (std::mem::take(&mut record.effects), record.provided.clone())
        };

        self.revert_effects(name, effects);

        let mut state = lock_state(&self.state);
        for service in provided {
            let owned = state
                .services
                .get(service)
                .map(|entry| entry.provider == name)
                .unwrap_or(false);
            if owned {
                state.services.remove(service);
            }
        }
        if let Some(record) = state.plugins.get_mut(name) {
            record.provided.clear();
            record.state = PluginState::Loaded;
        }
        Ok(())
    }

    fn revert_effects(&self, plugin: &'static str, effects: Vec<Effect>) {
        for effect in effects.into_iter().rev() {
            if std::panic::catch_unwind(AssertUnwindSafe(effect)).is_err() {
                tracing::error!(plugin, "plugin effect panicked while reverting");
            }
        }
    }

    // -----------------------------------------------------------------------
    // Reconciliation
    // -----------------------------------------------------------------------

    fn reconcile(&self) -> Result<(), KernelError> {
        #[derive(Clone, Copy)]
        enum Action {
            Activate(&'static str),
            Deactivate(&'static str),
        }

        loop {
            let action = {
                let state = lock_state(&self.state);

                let mut deactivate = None;
                for (name, record) in &state.plugins {
                    if record.state == PluginState::Active
                        && record
                            .plugin
                            .dependencies()
                            .iter()
                            .any(|dependency| !state.services.contains_key(*dependency))
                    {
                        deactivate = Some(Action::Deactivate(name));
                        break;
                    }
                }

                if deactivate.is_some() {
                    deactivate
                } else {
                    state.plugins.iter().find_map(|(name, record)| {
                        let ready = record.state == PluginState::Loaded
                            && record
                                .plugin
                                .dependencies()
                                .iter()
                                .all(|dependency| state.services.contains_key(*dependency));
                        ready.then_some(Action::Activate(name))
                    })
                }
            };

            match action {
                Some(Action::Activate(name)) => self.activate(name)?,
                Some(Action::Deactivate(name)) => self.deactivate_tree(name)?,
                None => break,
            }
        }

        self.detect_cycles()
    }

    /// Detect cycles among loaded plugins using their declared dependencies and
    /// provisions. A plugin that waits on a service nobody provides is not a
    /// cycle; it is simply inactive and may activate when a provider loads.
    fn detect_cycles(&self) -> Result<(), KernelError> {
        let state = lock_state(&self.state);

        let mut provider_of: BTreeMap<ServiceName, &'static str> = BTreeMap::new();
        for (name, record) in &state.plugins {
            if record.state == PluginState::Failed {
                continue;
            }
            for service in record.plugin.provides() {
                provider_of.entry(*service).or_insert(*name);
            }
        }

        let mut graph: BTreeMap<&'static str, Vec<&'static str>> = BTreeMap::new();
        for (name, record) in &state.plugins {
            if record.state == PluginState::Failed {
                continue;
            }
            let mut edges = Vec::new();
            for dependency in record.plugin.dependencies() {
                if let Some(provider) = provider_of.get(*dependency) {
                    edges.push(*provider);
                }
            }
            graph.insert(*name, edges);
        }

        fn visit(
            node: &'static str,
            graph: &BTreeMap<&'static str, Vec<&'static str>>,
            color: &mut BTreeMap<&'static str, u8>,
            stack: &mut Vec<&'static str>,
        ) -> Option<Vec<&'static str>> {
            match color.get(node).copied().unwrap_or(0) {
                1 => {
                    let start = stack.iter().position(|name| *name == node).unwrap_or(0);
                    return Some(stack[start..].to_vec());
                }
                2 => return None,
                _ => {}
            }

            color.insert(node, 1);
            stack.push(node);
            if let Some(edges) = graph.get(node) {
                for next in edges {
                    if let Some(cycle) = visit(next, graph, color, stack) {
                        return Some(cycle);
                    }
                }
            }
            stack.pop();
            color.insert(node, 2);
            None
        }

        let mut color = BTreeMap::new();
        let mut stack = Vec::new();
        for name in graph.keys().copied().collect::<Vec<_>>() {
            if color.get(name).copied().unwrap_or(0) == 0 {
                if let Some(cycle) = visit(name, &graph, &mut color, &mut stack) {
                    return Err(KernelError::DependencyCycle(cycle));
                }
            }
        }

        Ok(())
    }
}

/// The per-activation handle a plugin uses to publish services and register
/// effects. A context is valid only for the duration of `apply`; it is not
/// stored by the plugin and it is not a handle to the whole kernel.
pub struct Context {
    state: Arc<Mutex<State>>,
    plugin: &'static str,
    declared: &'static [ServiceName],
    pending: Mutex<Pending>,
}

impl Context {
    fn new(
        state: Arc<Mutex<State>>,
        plugin: &'static str,
        declared: &'static [ServiceName],
    ) -> Self {
        Self {
            state,
            plugin,
            declared,
            pending: Mutex::new(Pending::default()),
        }
    }

    pub fn plugin_name(&self) -> &'static str {
        self.plugin
    }

    /// Publish a service. The name must be in [`Plugin::provides`]; a plugin
    /// cannot smuggle an undeclared service into the kernel.
    pub fn provide<T: Any + Send + Sync>(
        &self,
        name: ServiceName,
        value: T,
    ) -> Result<(), KernelError> {
        if !self.declared.contains(&name) {
            return Err(KernelError::UndeclaredService {
                plugin: self.plugin,
                name,
            });
        }
        {
            let state = lock_state(&self.state);
            if state.services.contains_key(name) {
                return Err(KernelError::DuplicateService { name });
            }
        }
        let mut pending = lock_pending(&self.pending);
        if pending.services.contains_key(name) {
            return Err(KernelError::DuplicateService { name });
        }
        pending.services.insert(name, Arc::new(value));
        Ok(())
    }

    /// Look up a service without failing when it is absent. The pending map is
    /// checked first so a plugin can use a service it just published.
    pub fn inject<T: Any + Send + Sync>(
        &self,
        name: ServiceName,
    ) -> Result<Option<Arc<T>>, KernelError> {
        let existing = {
            let state = lock_state(&self.state);
            state.services.get(name).map(|entry| entry.value.clone())
        };

        let value = if let Some(value) = existing {
            value
        } else {
            let pending = lock_pending(&self.pending);
            match pending.services.get(name) {
                Some(value) => value.clone(),
                None => return Ok(None),
            }
        };

        value
            .downcast::<T>()
            .map(Some)
            .map_err(|_| KernelError::ServiceTypeMismatch {
                name,
                expected: type_name::<T>(),
            })
    }

    pub fn require<T: Any + Send + Sync>(&self, name: ServiceName) -> Result<Arc<T>, KernelError> {
        match self.inject(name)? {
            Some(value) => Ok(value),
            None => Err(KernelError::MissingDependency {
                plugin: self.plugin,
                service: name,
            }),
        }
    }

    /// Register a disposer. Effects run in reverse registration order when the
    /// plugin deactivates or when `apply` fails after this point.
    pub fn effect<F>(&self, effect: F)
    where
        F: FnOnce() + Send + 'static,
    {
        lock_pending(&self.pending).effects.push(Box::new(effect));
    }

    fn take_pending(&self) -> Pending {
        std::mem::take(&mut *lock_pending(&self.pending))
    }
}
