//! Contract tests for the plugin kernel.
//!
//! The kernel is the load-bearing piece of the "everything is a plugin"
//! direction. These tests pin the two properties the architecture depends on:
//!
//! - **Temporal composability:** every registration is an effect with a
//!   disposer. Unloading a plugin runs its disposers in reverse order and
//!   removes exactly what the plugin registered.
//! - **Spatial composability:** a plugin declares the services it needs. The
//!   kernel activates it only when they exist, deactivates dependents before a
//!   provider is removed, and never leaves a half-loaded plugin behind.

use lorebook_kernel::{
    CommandError, CommandInvocation, CommandRegistry, CommandSpec, ConfigStore, Context,
    CorePlugin, EventBus, Kernel, KernelError, Plugin, ServiceName,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn command(name: &str) -> CommandSpec {
    CommandSpec::new(name, "test command")
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

struct MathPlugin;

impl Plugin for MathPlugin {
    fn name(&self) -> &'static str {
        "test.math"
    }

    fn dependencies(&self) -> &'static [ServiceName] {
        &["commands"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let commands = ctx.require::<CommandRegistry>("commands")?;
        commands.register(command("test.add"), |inv: CommandInvocation| {
            let a = inv
                .args
                .get("a")
                .and_then(Value::as_i64)
                .ok_or_else(|| CommandError::InvalidArgs("a".into()))?;
            let b = inv
                .args
                .get("b")
                .and_then(Value::as_i64)
                .ok_or_else(|| CommandError::InvalidArgs("b".into()))?;
            Ok(json!(a + b))
        })?;

        let commands = commands.clone();
        ctx.effect(move || {
            commands.unregister("test.add");
        });
        Ok(())
    }
}

struct EffectPlugin {
    log: Arc<Mutex<Vec<&'static str>>>,
}

impl Plugin for EffectPlugin {
    fn name(&self) -> &'static str {
        "test.effects"
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let first = self.log.clone();
        ctx.effect(move || first.lock().unwrap().push("first"));

        let second = self.log.clone();
        ctx.effect(move || second.lock().unwrap().push("second"));
        Ok(())
    }
}

struct ProviderPlugin {
    log: Arc<Mutex<Vec<&'static str>>>,
}

impl Plugin for ProviderPlugin {
    fn name(&self) -> &'static str {
        "test.provider"
    }

    fn provides(&self) -> &'static [ServiceName] {
        &["greeting"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        ctx.provide("greeting", "hello".to_string())?;
        let log = self.log.clone();
        ctx.effect(move || log.lock().unwrap().push("provider.off"));
        Ok(())
    }
}

struct ConsumerPlugin {
    log: Arc<Mutex<Vec<&'static str>>>,
    active: Arc<AtomicUsize>,
}

impl Plugin for ConsumerPlugin {
    fn name(&self) -> &'static str {
        "test.consumer"
    }

    fn dependencies(&self) -> &'static [ServiceName] {
        &["greeting"]
    }

    fn provides(&self) -> &'static [ServiceName] {
        &["consumer_value"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let greeting = ctx.require::<String>("greeting")?;
        ctx.provide("consumer_value", greeting.as_str().to_owned())?;
        self.active.fetch_add(1, Ordering::SeqCst);

        let log = self.log.clone();
        let active = self.active.clone();
        ctx.effect(move || {
            log.lock().unwrap().push("consumer.off");
            active.fetch_sub(1, Ordering::SeqCst);
        });
        Ok(())
    }
}

struct ServicePlugin {
    plugin: &'static str,
    service: &'static str,
    provides: &'static [ServiceName],
}

impl Plugin for ServicePlugin {
    fn name(&self) -> &'static str {
        self.plugin
    }

    fn provides(&self) -> &'static [ServiceName] {
        self.provides
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        ctx.provide(self.service, self.plugin.to_owned())?;
        Ok(())
    }
}

struct CycleA;

impl Plugin for CycleA {
    fn name(&self) -> &'static str {
        "test.cycle-a"
    }

    fn dependencies(&self) -> &'static [ServiceName] {
        &["test.b"]
    }

    fn provides(&self) -> &'static [ServiceName] {
        &["test.a"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        ctx.provide("test.a", "a".to_owned())?;
        Ok(())
    }
}

struct CycleB;

impl Plugin for CycleB {
    fn name(&self) -> &'static str {
        "test.cycle-b"
    }

    fn dependencies(&self) -> &'static [ServiceName] {
        &["test.a"]
    }

    fn provides(&self) -> &'static [ServiceName] {
        &["test.b"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        ctx.provide("test.b", "b".to_owned())?;
        Ok(())
    }
}

struct WrongTypePlugin;

impl Plugin for WrongTypePlugin {
    fn name(&self) -> &'static str {
        "test.wrong-type"
    }

    fn dependencies(&self) -> &'static [ServiceName] {
        &["greeting"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        ctx.require::<u32>("greeting")?;
        Ok(())
    }
}

struct FailingPlugin {
    reverted: Arc<AtomicUsize>,
}

impl Plugin for FailingPlugin {
    fn name(&self) -> &'static str {
        "test.failing"
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let reverted = self.reverted.clone();
        ctx.effect(move || {
            reverted.fetch_add(1, Ordering::SeqCst);
        });
        Err(KernelError::PluginFailed {
            plugin: "test.failing",
            message: "deliberate failure".into(),
        })
    }
}

struct UndeclaredPlugin;

impl Plugin for UndeclaredPlugin {
    fn name(&self) -> &'static str {
        "test.undeclared"
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        ctx.provide("sneaky", "not declared".to_owned())?;
        Ok(())
    }
}

/// A second implementation of the core contract. It deliberately has a
/// different plugin name and command id: the kernel composes services, it does
/// not recognise a privileged plugin by the string `lorebook.core`.
struct ReplacementCore;

impl Plugin for ReplacementCore {
    fn name(&self) -> &'static str {
        "test.replacement-core"
    }

    fn provides(&self) -> &'static [ServiceName] {
        &["commands", "events", "config"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        ctx.provide("commands", CommandRegistry::new())?;
        let commands = ctx.require::<CommandRegistry>("commands")?;
        commands.register(
            CommandSpec::new("replacement.ping", "replacement core health check"),
            |_invocation| Ok(json!({"replacement": true})),
        )?;
        ctx.provide("events", EventBus::new())?;
        ctx.provide("config", ConfigStore::new())?;
        Ok(())
    }
}

struct CoreDependent;

impl Plugin for CoreDependent {
    fn name(&self) -> &'static str {
        "test.core-dependent"
    }

    fn dependencies(&self) -> &'static [ServiceName] {
        &["commands"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let commands = ctx.require::<CommandRegistry>("commands")?;
        commands.register(
            CommandSpec::new("test.dependent", "uses whichever core is loaded"),
            |_invocation| Ok(json!({"dependent": true})),
        )?;
        let commands = commands.clone();
        ctx.effect(move || {
            commands.unregister("test.dependent");
        });
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn core_is_a_plugin_and_provides_commands_events_and_config() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();

    assert!(kernel.is_active("lorebook.core"));

    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .expect("core provides commands");
    assert_eq!(
        commands.invoke("core.ping", json!({})).unwrap(),
        json!({"pong": true})
    );

    let events = kernel
        .require_service::<EventBus>("events")
        .expect("core provides events");
    let config = kernel
        .require_service::<ConfigStore>("config")
        .expect("core provides config");

    config.set_default("ui.density", json!("comfortable"));
    assert_eq!(config.get("ui.density"), Some(json!("comfortable")));

    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_for_handler = seen.clone();
    let listener = events.on("book_added", move |event| {
        seen_for_handler.lock().unwrap().push(event.name.clone());
    });
    events.emit("book_added", json!({"book": 1}));
    assert_eq!(&*seen.lock().unwrap(), &["book_added".to_string()]);
    assert!(events.off(listener));
    events.emit("book_added", json!({"book": 2}));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn a_kernel_without_core_keeps_dependents_loaded_and_inactive() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CoreDependent)).unwrap();

    assert!(!kernel.is_active("test.core-dependent"));
    assert!(kernel.plugin_names().contains(&"test.core-dependent"));
    assert!(kernel.service_names().is_empty());
}

#[test]
fn a_replacement_core_activates_dependents() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CoreDependent)).unwrap();
    kernel.load(Arc::new(ReplacementCore)).unwrap();

    assert!(kernel.is_active("test.replacement-core"));
    assert!(kernel.is_active("test.core-dependent"));
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert_eq!(
        commands.invoke("replacement.ping", json!({})).unwrap(),
        json!({"replacement": true})
    );
    assert_eq!(
        commands.invoke("test.dependent", json!({})).unwrap(),
        json!({"dependent": true})
    );
}

#[test]
fn core_can_be_unloaded_and_reinstalled() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(CoreDependent)).unwrap();
    let first = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert!(first.contains("core.ping"));
    assert!(first.contains("test.dependent"));

    kernel.unload("lorebook.core").unwrap();

    assert!(!kernel.is_active("lorebook.core"));
    assert!(!kernel.is_active("test.core-dependent"));
    assert!(kernel.service_names().is_empty());
    assert!(!first.contains("test.dependent"));

    kernel.load(Arc::new(CorePlugin)).unwrap();

    assert!(kernel.is_active("lorebook.core"));
    assert!(kernel.is_active("test.core-dependent"));
    let second = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert_eq!(
        second.invoke("core.ping", json!({})).unwrap(),
        json!({"pong": true})
    );
    assert_eq!(
        second.invoke("test.dependent", json!({})).unwrap(),
        json!({"dependent": true})
    );
}

#[test]
fn unloading_core_removes_services_and_commands() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(CoreDependent)).unwrap();

    kernel.unload("lorebook.core").unwrap();

    assert!(matches!(
        kernel.require_service::<CommandRegistry>("commands"),
        Err(KernelError::MissingService { name: "commands" })
    ));
    assert!(!kernel.is_active("test.core-dependent"));
}

#[test]
fn a_runtime_plugin_name_can_be_unloaded() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(MathPlugin)).unwrap();

    kernel.unload_name("test.math").unwrap();

    assert!(!kernel.is_active("test.math"));
    assert!(matches!(
        kernel.unload_name("test.missing"),
        Err(KernelError::UnknownPluginName(name)) if name == "test.missing"
    ));
}

#[test]
fn a_plugin_command_disappears_when_the_plugin_is_unloaded() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(MathPlugin)).unwrap();

    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert_eq!(
        commands
            .invoke("test.add", json!({"a": 2, "b": 3}))
            .unwrap(),
        json!(5)
    );

    kernel.unload("test.math").unwrap();

    assert!(!kernel.is_active("test.math"));
    assert!(matches!(
        commands.invoke("test.add", json!({})),
        Err(CommandError::NotFound(_))
    ));
}

#[test]
fn effects_revert_in_lifo_order() {
    let kernel = Kernel::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    kernel
        .load(Arc::new(EffectPlugin { log: log.clone() }))
        .unwrap();

    kernel.unload("test.effects").unwrap();

    assert_eq!(&*log.lock().unwrap(), &["second", "first"]);
}

#[test]
fn a_dependent_waits_for_its_service_and_is_reverted_before_the_provider() {
    let kernel = Kernel::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let active = Arc::new(AtomicUsize::new(0));

    kernel
        .load(Arc::new(ConsumerPlugin {
            log: log.clone(),
            active: active.clone(),
        }))
        .unwrap();
    assert!(!kernel.is_active("test.consumer"));
    assert_eq!(active.load(Ordering::SeqCst), 0);

    kernel
        .load(Arc::new(ProviderPlugin { log: log.clone() }))
        .unwrap();
    assert!(kernel.is_active("test.consumer"));
    assert!(kernel.is_active("test.provider"));
    assert_eq!(active.load(Ordering::SeqCst), 1);
    assert_eq!(
        kernel
            .require_service::<String>("consumer_value")
            .unwrap()
            .as_str(),
        "hello"
    );

    kernel.unload("test.provider").unwrap();

    assert!(!kernel.is_active("test.consumer"));
    assert!(!kernel.is_active("test.provider"));
    assert_eq!(active.load(Ordering::SeqCst), 0);
    assert_eq!(&*log.lock().unwrap(), &["consumer.off", "provider.off"]);
    assert!(kernel.service::<String>("greeting").is_none());
    assert!(kernel.service::<String>("consumer_value").is_none());
}

#[test]
fn duplicate_service_registration_is_refused_and_rolls_the_plugin_back() {
    let kernel = Kernel::new();
    kernel
        .load(Arc::new(ServicePlugin {
            plugin: "test.one",
            service: "shared",
            provides: &["shared"],
        }))
        .unwrap();

    let error = kernel
        .load(Arc::new(ServicePlugin {
            plugin: "test.two",
            service: "shared",
            provides: &["shared"],
        }))
        .unwrap_err();

    assert!(matches!(
        error,
        KernelError::DuplicateService { name: "shared" }
    ));
    assert!(kernel.is_active("test.one"));
    assert!(!kernel.is_active("test.two"));
    assert_eq!(
        kernel.service::<String>("shared").unwrap().as_str(),
        "test.one"
    );
}

#[test]
fn a_dependency_cycle_is_reported_without_activating_either_plugin() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CycleA)).unwrap();

    let error = kernel.load(Arc::new(CycleB)).unwrap_err();

    assert!(matches!(error, KernelError::DependencyCycle(_)));
    assert!(!kernel.is_active("test.cycle-a"));
    assert!(!kernel.is_active("test.cycle-b"));
}

#[test]
fn a_service_type_mismatch_is_an_error_not_a_panic() {
    let kernel = Kernel::new();
    kernel
        .load(Arc::new(ProviderPlugin {
            log: Arc::new(Mutex::new(Vec::new())),
        }))
        .unwrap();

    let error = kernel.load(Arc::new(WrongTypePlugin)).unwrap_err();

    assert!(matches!(
        error,
        KernelError::ServiceTypeMismatch {
            name: "greeting",
            ..
        }
    ));
    assert!(!kernel.is_active("test.wrong-type"));
}

#[test]
fn a_failed_apply_runs_the_effects_it_registered() {
    let kernel = Kernel::new();
    let reverted = Arc::new(AtomicUsize::new(0));

    let error = kernel
        .load(Arc::new(FailingPlugin {
            reverted: reverted.clone(),
        }))
        .unwrap_err();

    assert!(matches!(error, KernelError::PluginFailed { .. }));
    assert_eq!(reverted.load(Ordering::SeqCst), 1);
    assert!(!kernel.is_active("test.failing"));
    assert!(!kernel.plugin_names().contains(&"test.failing"));
}

#[test]
fn a_plugin_cannot_provide_a_service_it_did_not_declare() {
    let kernel = Kernel::new();

    let error = kernel.load(Arc::new(UndeclaredPlugin)).unwrap_err();

    assert!(matches!(
        error,
        KernelError::UndeclaredService {
            plugin: "test.undeclared",
            name: "sneaky"
        }
    ));
    assert!(!kernel.is_active("test.undeclared"));
    assert!(kernel.service::<String>("sneaky").is_none());
}

#[test]
fn command_history_survives_a_registry_reload() {
    let path = std::env::temp_dir().join(format!(
        "lorebook-history-{}-{:?}.jsonl",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let registry = CommandRegistry::with_history_file(path.clone());
    registry
        .register(CommandSpec::new("test.ok", "succeeds"), |_| {
            Ok(serde_json::json!({"ok": true}))
        })
        .unwrap();
    registry
        .register(CommandSpec::new("test.fail", "fails"), |_| {
            Err(CommandError::Handler("nope".into()))
        })
        .unwrap();
    registry.invoke("test.ok", serde_json::json!({})).unwrap();
    assert!(registry.invoke("test.fail", serde_json::json!({})).is_err());
    let history = registry.history(10);
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].name, "test.ok");
    assert!(history[0].ok);
    assert_eq!(history[1].name, "test.fail");
    assert!(!history[1].ok);
    assert!(history[1].error.as_deref().unwrap().contains("nope"));

    drop(registry);
    let reloaded = CommandRegistry::with_history_file(path.clone());
    let history = reloaded.history(10);
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].name, "test.fail");
    let _ = std::fs::remove_file(path);
}

#[test]
fn command_specs_declare_undo_and_permissions_and_invoke_as_enforces_them() {
    let registry = CommandRegistry::new();
    registry
        .register(
            CommandSpec::new("test.write", "writes")
                .undoable()
                .permission("library.write"),
            |_| Ok(serde_json::json!({"ok": true})),
        )
        .unwrap();
    let listed = registry.list();
    let spec = listed
        .iter()
        .find(|command| command.name == "test.write")
        .unwrap();
    assert!(spec.undoable);
    assert_eq!(spec.permissions, vec!["library.write".to_string()]);

    let denied = registry
        .invoke_as("test.write", serde_json::json!({}), Some(&[]))
        .unwrap_err();
    assert!(matches!(
        denied,
        CommandError::Denied { ref permission, .. } if permission == "library.write"
    ));
    let granted = vec!["library.write".to_string()];
    registry
        .invoke_as("test.write", serde_json::json!({}), Some(&granted))
        .unwrap();
    registry
        .invoke("test.write", serde_json::json!({}))
        .unwrap();
}

#[test]
fn core_replay_reruns_the_last_successful_command_with_its_arguments() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    commands
        .register(CommandSpec::new("test.echo", "echo"), move |invocation| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(invocation.args)
        })
        .unwrap();
    commands
        .invoke("test.echo", serde_json::json!({"n": 1}))
        .unwrap();
    let replayed = commands
        .invoke("core.replay", serde_json::json!({}))
        .unwrap();
    assert_eq!(replayed, serde_json::json!({"n": 1}));
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

    let named = commands
        .invoke("core.replay", serde_json::json!({"name": "test.echo"}))
        .unwrap();
    assert_eq!(named, serde_json::json!({"n": 1}));
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
}
