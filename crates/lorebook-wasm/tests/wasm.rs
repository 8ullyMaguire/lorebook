use lorebook_kernel::{CommandRegistry, CorePlugin, EventBus, Kernel};
use lorebook_wasm::{Manifest, WasmPlugin};
use serde_json::json;
use std::sync::Arc;

const HELLO_WAT: &str = r#"
(module
  (import "lorebook" "register" (func $register (param i32 i32 i32 i32) (result i32)))
  (import "lorebook" "log" (func $log (param i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "demo.hello")
  (data (i32.const 16) "say hello")
  (data (i32.const 32) "\0f\00\00\00{\"from\":\"wasm\"}")
  (func (export "lorebook_register") (result i32)
    i32.const 0
    i32.const 10
    i32.const 16
    i32.const 9
    call $register)
  (func (export "lorebook_run") (param i32 i32 i32 i32) (result i32)
    i32.const 32)
)
"#;

fn manifest(with_capability: bool) -> Manifest {
    Manifest {
        id: "demo".into(),
        name: "Demo".into(),
        version: "1.0.0".into(),
        capabilities: if with_capability {
            vec!["commands.register".into()]
        } else {
            vec![]
        },
    }
}

#[test]
fn a_wasm_plugin_registers_and_runs_a_command() {
    let plugin = WasmPlugin::from_bytes(manifest(true), HELLO_WAT.as_bytes().to_vec()).unwrap();
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(plugin)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let result = commands.invoke("demo.hello", json!({})).unwrap();
    assert_eq!(result, json!({"from": "wasm"}));
}

#[test]
fn a_plugin_without_the_register_capability_is_refused() {
    let error = WasmPlugin::from_bytes(manifest(false), HELLO_WAT.as_bytes().to_vec()).unwrap_err();
    assert!(error.to_string().contains("commands.register"));
}

#[test]
fn a_plugin_cannot_register_outside_its_namespace() {
    let bad = HELLO_WAT.replace("demo.hello", "other.hello");
    let error = WasmPlugin::from_bytes(manifest(true), bad.as_bytes().to_vec()).unwrap_err();
    assert!(error.to_string().contains("must start with"));
}

#[test]
fn fuel_stops_an_infinite_plugin() {
    let looping = r#"
(module
  (import "lorebook" "register" (func $register (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "demo.spin")
  (data (i32.const 16) "spin forever")
  (func (export "lorebook_register") (result i32)
    i32.const 0 i32.const 9 i32.const 16 i32.const 12 call $register)
  (func (export "lorebook_run") (param i32 i32 i32 i32) (result i32)
    (loop $forever br $forever)
    i32.const 0)
)
"#;
    let plugin = WasmPlugin::from_bytes(manifest(true), looping.as_bytes().to_vec()).unwrap();
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(plugin)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let error = commands.invoke("demo.spin", json!({})).unwrap_err();
    assert!(error.to_string().contains("fuel"), "{error}");
}

#[test]
fn a_broken_module_fails_at_load_not_at_invocation() {
    let error = WasmPlugin::from_bytes(manifest(true), b"not wasm".to_vec()).unwrap_err();
    assert!(error.to_string().contains("wasm"));
}

const ALLOC_WAT: &str = r#"
(module
  (import "lorebook" "register" (func $register (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "demo.alloc")
  (data (i32.const 16) "allocator fixture")
  (data (i32.const 1024) "\12\00\00\00{\"allocated\":true}")
  (func (export "lorebook_alloc") (param i32) (result i32)
    i32.const 2048)
  (func (export "lorebook_register") (result i32)
    i32.const 0 i32.const 10 i32.const 16 i32.const 17 call $register)
  (func (export "lorebook_run") (param i32 i32 i32 i32) (result i32)
    i32.const 1024)
)
"#;

#[test]
fn a_guest_allocator_keeps_host_input_out_of_the_result_region() {
    let plugin = WasmPlugin::from_bytes(manifest(true), ALLOC_WAT.as_bytes().to_vec()).unwrap();
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(plugin)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert_eq!(
        commands.invoke("demo.alloc", json!({})).unwrap(),
        json!({"allocated": true})
    );
}

const EMIT_WAT: &str = r#"
(module
  (import "lorebook" "register" (func $register (param i32 i32 i32 i32) (result i32)))
  (import "lorebook" "emit" (func $emit (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "demo.hello")
  (data (i32.const 16) "say hello")
  (data (i32.const 32) "\0f\00\00\00{\"from\":\"wasm\"}")
  (data (i32.const 64) "demo.evt")
  (data (i32.const 80) "{\"n\":1}")
  (func (export "lorebook_register") (result i32)
    i32.const 0 i32.const 10 i32.const 16 i32.const 9 call $register)
  (func (export "lorebook_run") (param i32 i32 i32 i32) (result i32)
    i32.const 64 i32.const 8 i32.const 80 i32.const 7 call $emit drop
    i32.const 32)
)
"#;

#[test]
fn a_plugin_with_events_emit_publishes_after_the_command() {
    let mut manifest = Manifest {
        id: "demo".into(),
        name: "Demo".into(),
        version: "1.0.0".into(),
        capabilities: vec!["commands.register".into(), "events.emit".into()],
    };
    let plugin = WasmPlugin::from_bytes(manifest.clone(), EMIT_WAT.as_bytes().to_vec()).unwrap();
    let kernel = Kernel::new();
    kernel.load(std::sync::Arc::new(CorePlugin)).unwrap();
    kernel.load(std::sync::Arc::new(plugin)).unwrap();
    let bus = kernel.require_service::<EventBus>("events").unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    bus.on("demo.evt", move |event| {
        sink.lock().unwrap().push(event.payload.clone());
    });
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands.invoke("demo.hello", json!({})).unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![json!({"n": 1})]);

    manifest
        .capabilities
        .retain(|capability| capability != "events.emit");
    let denied = WasmPlugin::from_bytes(manifest, EMIT_WAT.as_bytes().to_vec()).unwrap();
    let kernel = Kernel::new();
    kernel.load(std::sync::Arc::new(CorePlugin)).unwrap();
    kernel.load(std::sync::Arc::new(denied)).unwrap();
    let bus = kernel.require_service::<EventBus>("events").unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    bus.on("demo.evt", move |event| {
        sink.lock().unwrap().push(event.payload.clone());
    });
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    commands.invoke("demo.hello", json!({})).unwrap();
    assert!(seen.lock().unwrap().is_empty(), "emit must be denied");
}

const STATE_SET_WAT: &str = r#"
(module
  (import "lorebook" "register" (func $register (param i32 i32 i32 i32) (result i32)))
  (import "lorebook" "state_set" (func $set (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "counter")
  (data (i32.const 16) "\"1\"")
  (data (i32.const 32) "demo.set")
  (data (i32.const 48) "set")
  (data (i32.const 64) "\0b\00\00\00{\"ok\":true}")
  (func (export "lorebook_register") (result i32)
    i32.const 32 i32.const 8 i32.const 48 i32.const 3 call $register)
  (func (export "lorebook_run") (param i32 i32 i32 i32) (result i32)
    i32.const 0 i32.const 7 i32.const 16 i32.const 3 call $set drop
    i32.const 64)
)
"#;

const STATE_GET_WAT: &str = r#"
(module
  (import "lorebook" "register" (func $register (param i32 i32 i32 i32) (result i32)))
  (import "lorebook" "state_get" (func $get (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "counter")
  (data (i32.const 32) "demo.get")
  (data (i32.const 48) "get")
  (func (export "lorebook_register") (result i32)
    i32.const 32 i32.const 8 i32.const 48 i32.const 3 call $register)
  (func (export "lorebook_run") (param i32 i32 i32 i32) (result i32)
    i32.const 0 i32.const 7 i32.const 256 i32.const 64 call $get drop
    i32.const 256)
)
"#;

#[test]
fn plugin_state_survives_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let state_path = dir.path().join("demo.state.json");
    let mut persist = manifest(true);
    persist.capabilities.push("state.persist".into());

    let setter = WasmPlugin::from_bytes(persist.clone(), STATE_SET_WAT.as_bytes().to_vec())
        .unwrap()
        .with_state_path(&state_path);
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(setter)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert_eq!(
        commands.invoke("demo.set", json!({})).unwrap(),
        json!({"ok": true})
    );
    let saved = std::fs::read_to_string(&state_path).unwrap();
    assert!(saved.contains("counter"), "{saved}");

    drop(kernel);
    let getter = WasmPlugin::from_bytes(persist, STATE_GET_WAT.as_bytes().to_vec())
        .unwrap()
        .with_state_path(&state_path);
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(getter)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert_eq!(commands.invoke("demo.get", json!({})).unwrap(), json!("1"));
}

#[test]
fn the_catalog_installs_reloads_and_uninstalls_a_bundled_plugin() {
    use lorebook_wasm::{BundledPlugin, CatalogPlugin};
    use std::path::PathBuf;

    const DEMO_MANIFEST: &str = r#"
id = "demo"
name = "Demo"
version = "1.0.0"
capabilities = ["commands.register"]
"#;

    let dir = tempfile::tempdir().unwrap();
    let artifact = BundledPlugin {
        id: "demo",
        manifest: DEMO_MANIFEST,
        wasm: HELLO_WAT.as_bytes(),
    };
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel
        .load(Arc::new(CatalogPlugin::with_bundled(
            kernel.clone(),
            Some(PathBuf::from(dir.path())),
            vec![artifact],
        )))
        .unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();

    let installed = commands
        .invoke("plugins.install_bundled", json!({}))
        .unwrap();
    assert_eq!(installed["plugins"][0]["status"], json!("installed"));
    assert_eq!(
        commands.invoke("demo.hello", json!({})).unwrap()["from"],
        json!("wasm")
    );
    let listed = commands.invoke("plugins.list", json!({})).unwrap();
    assert_eq!(listed["plugins"][0]["active"], json!(true));

    let skipped = commands
        .invoke("plugins.install_bundled", json!({}))
        .unwrap();
    assert_eq!(skipped["plugins"][0]["status"], json!("skipped"));

    commands
        .invoke("plugins.reload", json!({"id": "demo"}))
        .unwrap();
    assert!(kernel.is_active("lorebook.wasm.demo"));
    commands
        .invoke("plugins.uninstall", json!({"id": "demo"}))
        .unwrap();
    assert!(!kernel.is_active("lorebook.wasm.demo"));
    assert!(!dir.path().join("demo.wasm").exists());
}

#[test]
fn invalid_plugin_ids_are_refused() {
    use lorebook_wasm::CatalogPlugin;

    let dir = tempfile::tempdir().unwrap();
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel
        .load(Arc::new(CatalogPlugin::new(dir.path())))
        .unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let error = commands
        .invoke("plugins.uninstall", json!({"id": "../escape"}))
        .unwrap_err();
    assert!(error.to_string().contains("plugin id"));
}

#[test]
fn the_catalog_lists_manifests_and_reports_broken_ones() {
    use lorebook_kernel::{CommandRegistry, CorePlugin, Kernel};
    use lorebook_wasm::CatalogPlugin;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("hello.toml"),
        r#"
id = "hello"
name = "Hello"
version = "1.0"
capabilities = ["commands.register", "state.persist"]
"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("hello.wasm"), b"not instantiated here").unwrap();
    std::fs::write(dir.path().join("broken.toml"), "id = [").unwrap();
    std::fs::write(dir.path().join("orphan.wasm"), b"orphan").unwrap();

    let kernel = Kernel::new();
    kernel.load(std::sync::Arc::new(CorePlugin)).unwrap();
    kernel
        .load(std::sync::Arc::new(CatalogPlugin::new(dir.path())))
        .unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let listed = commands.invoke("plugins.list", json!({})).unwrap();
    let plugins = listed["plugins"].as_array().unwrap();
    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0]["id"], json!("hello"));
    assert_eq!(plugins[0]["module"], json!(true));
    assert_eq!(plugins[0]["capabilities"][1], json!("state.persist"));
    assert_eq!(listed["errors"].as_array().unwrap().len(), 1);
}

const CALL_WAT: &str = r#"
(module
  (import "lorebook" "register" (func $register (param i32 i32 i32 i32) (result i32)))
  (import "lorebook" "invoke" (func $invoke (param i32 i32 i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "demo.call")
  (data (i32.const 16) "call core.ping")
  (data (i32.const 40) "core.ping")
  (data (i32.const 64) "{}")
  (func (export "lorebook_register") (result i32)
    i32.const 0 i32.const 9 i32.const 16 i32.const 14 call $register)
  (func (export "lorebook_run") (param i32 i32 i32 i32) (result i32)
    i32.const 40 i32.const 9 i32.const 64 i32.const 2
    i32.const 100 i32.const 200 call $invoke
    i32.const 0
    i32.lt_s
    if (result i32)
      i32.const 0
    else
      i32.const 100
    end)
)
"#;

fn call_manifest(can_call: bool) -> Manifest {
    let mut capabilities = vec!["commands.register".to_string()];
    if can_call {
        capabilities.push("commands.call:core.ping".to_string());
    }
    Manifest {
        id: "demo".into(),
        name: "Demo".into(),
        version: "1.0.0".into(),
        capabilities,
    }
}

#[test]
fn a_plugin_with_commands_call_invokes_another_command() {
    let plugin = WasmPlugin::from_bytes(call_manifest(true), CALL_WAT.as_bytes().to_vec()).unwrap();
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(plugin)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert_eq!(
        commands.invoke("demo.call", json!({})).unwrap(),
        json!({"pong": true})
    );
}

#[test]
fn commands_call_is_denied_without_the_capability() {
    let plugin =
        WasmPlugin::from_bytes(call_manifest(false), CALL_WAT.as_bytes().to_vec()).unwrap();
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(plugin)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert_eq!(
        commands.invoke("demo.call", json!({})).unwrap(),
        json!(null)
    );
}

#[test]
fn commands_call_is_scoped_to_the_manifest_pattern() {
    let mut manifest = call_manifest(false);
    manifest.capabilities.push("commands.call:other.*".into());
    let plugin = WasmPlugin::from_bytes(manifest, CALL_WAT.as_bytes().to_vec()).unwrap();
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(plugin)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    assert_eq!(
        commands.invoke("demo.call", json!({})).unwrap(),
        json!(null)
    );
}
