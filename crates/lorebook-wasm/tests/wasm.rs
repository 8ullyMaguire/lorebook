use lorebook_kernel::{CommandRegistry, CorePlugin, Kernel};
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
