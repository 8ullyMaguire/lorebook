//! A deny-by-default WASM plugin host.
//!
//! A plugin is a `.wasm` module plus a sibling `.toml` manifest. The manifest
//! lists capabilities; the only capability this slice grants is
//! `commands.register`. A module without it is refused before instantiation.
//!
//! ABI (module ``lorebook``):
//! - host import `register(name_ptr, name_len, desc_ptr, desc_len) -> i32`
//! - host import `log(ptr, len)`
//! - host import `emit(name_ptr, name_len, payload_ptr, payload_len) -> i32`
//!   (only with the `events.emit` capability)
//! - host import `state_set(key_ptr, key_len, value_ptr, value_len) -> i32`
//!   and `state_get(key_ptr, key_len, out_ptr, out_cap) -> i32`
//!   (only with the `state.persist` capability; `state_get` writes
//!   `[u32 length][UTF-8 value]` and returns 0, -1 missing, -2 too small)
//! - host import `invoke(name_ptr, name_len, args_ptr, args_len, out_ptr,
//!   out_cap) -> i32` (only with the `commands.call` capability; writes
//!   `[u32 length][UTF-8 JSON]`, returns 0, -1 denied/unknown, -2 memory,
//!   -7 short buffer)
//! - export `lorebook_register() -> i32`
//! - export `lorebook_run(name_ptr, name_len, args_ptr, args_len) -> i32`
//!
//! `lorebook_run` returns a pointer to `[u32 little-endian length][UTF-8 JSON]`.
//! Zero means null; a negative result is an error. Each invocation gets a fresh
//! store and 5 million fuel, so a plugin cannot loop forever or keep state
//! between calls by accident.

use lorebook_kernel::{
    CommandError, CommandInvocation, CommandRegistry, CommandSpec, Context, EventBus, KernelError,
    Plugin,
};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use wasmi::{Caller, Config, Engine, Extern, Linker, Memory, Module, Store};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Registration {
    pub name: String,
    pub description: String,
}

#[derive(Default)]
struct HostState {
    registrations: Vec<Registration>,
    logs: Vec<String>,
    events: Vec<(String, Value)>,
    state: std::collections::HashMap<String, String>,
    state_path: Option<PathBuf>,
    can_register: bool,
    can_emit: bool,
    can_persist: bool,
    allowed_calls: Vec<String>,
    commands: Option<Arc<CommandRegistry>>,
}

#[derive(Debug)]
pub struct WasmPlugin {
    manifest: Manifest,
    wasm: Arc<Vec<u8>>,
    plugin_name: &'static str,
    state_path: Option<PathBuf>,
}

impl WasmPlugin {
    pub fn from_file(wasm_path: &Path) -> Result<Self, WasmError> {
        let manifest_path = wasm_path.with_extension("toml");
        let manifest_text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| WasmError::Manifest(format!("{}: {e}", manifest_path.display())))?;
        let manifest: Manifest = toml::from_str(&manifest_text)
            .map_err(|e| WasmError::Manifest(format!("{}: {e}", manifest_path.display())))?;
        let wasm = std::fs::read(wasm_path)
            .map_err(|e| WasmError::Wasm(format!("{}: {e}", wasm_path.display())))?;
        let mut plugin = Self::from_bytes(manifest, wasm)?;
        plugin.state_path = Some(wasm_path.with_extension("state.json"));
        Ok(plugin)
    }

    pub fn from_bytes(manifest: Manifest, wasm: Vec<u8>) -> Result<Self, WasmError> {
        if manifest.id.trim().is_empty() {
            return Err(WasmError::Manifest("id is empty".into()));
        }
        // Instantiate once at load time so a bad module or bad registration
        // fails the plugin load, not a user's command later.
        let (registrations, _) = instantiate(&wasm, &manifest)?;
        if registrations.is_empty() {
            return Err(WasmError::Wasm(
                "plugin registered no commands; refusing an inert plugin".into(),
            ));
        }
        if let Some(bad) = registrations
            .iter()
            .find(|registration| !registration.name.starts_with(&format!("{}.", manifest.id)))
        {
            return Err(WasmError::Capability(format!(
                "command {:?} must start with {:?}",
                bad.name, manifest.id
            )));
        }
        let plugin_name: &'static str =
            Box::leak(format!("lorebook.wasm.{}", manifest.id).into_boxed_str());
        Ok(Self {
            manifest,
            wasm: Arc::new(wasm),
            plugin_name,
            state_path: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Store persistent plugin state at `path`. The default file plugin gets a
    /// sibling `*.state.json`; this builder exists for embedded plugins and
    /// tests that do not live in the plugin directory.
    pub fn with_state_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.state_path = Some(path.into());
        self
    }
}

impl Plugin for WasmPlugin {
    fn name(&self) -> &'static str {
        self.plugin_name
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["commands", "events"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let commands = ctx.require::<CommandRegistry>("commands")?;
        let events = ctx.require::<EventBus>("events")?;
        let (registrations, _) =
            instantiate(&self.wasm, &self.manifest).map_err(|e| KernelError::PluginFailed {
                plugin: Box::leak(format!("lorebook.wasm:{}", self.manifest.id).into_boxed_str()),
                message: e.to_string(),
            })?;
        for registration in registrations {
            if !registration
                .name
                .starts_with(&format!("{}.", self.manifest.id))
            {
                return Err(KernelError::PluginFailed {
                    plugin: self.plugin_name,
                    message: format!(
                        "command {:?} must start with {:?}",
                        registration.name, self.manifest.id
                    ),
                });
            }
            let wasm = self.wasm.clone();
            let manifest = self.manifest.clone();
            let command = registration.name.clone();
            let events = events.clone();
            let nested_commands = commands.clone();
            let state_path = self.state_path.clone();
            commands
                .register(
                    CommandSpec::new(registration.name, registration.description),
                    move |invocation: CommandInvocation| {
                        run(
                            &wasm,
                            &manifest,
                            &command,
                            &invocation.args,
                            &events,
                            nested_commands.clone(),
                            state_path.as_deref(),
                        )
                    },
                )
                .map_err(|e| KernelError::PluginFailed {
                    plugin: self.plugin_name,
                    message: e.to_string(),
                })?;
        }
        Ok(())
    }
}

fn engine() -> Engine {
    let mut config = Config::default();
    config.consume_fuel(true);
    Engine::new(&config)
}

fn instantiate(
    wasm: &[u8],
    manifest: &Manifest,
) -> Result<(Vec<Registration>, Store<HostState>), WasmError> {
    let can_register = manifest
        .capabilities
        .iter()
        .any(|capability| capability == "commands.register");
    let can_emit = manifest
        .capabilities
        .iter()
        .any(|capability| capability == "events.emit");
    if !can_register {
        return Err(WasmError::Capability(
            "manifest lacks the commands.register capability".into(),
        ));
    }
    let engine = engine();
    let module = Module::new(&engine, wasm).map_err(|e| WasmError::Wasm(e.to_string()))?;
    let mut store = Store::new(
        &engine,
        HostState {
            can_register,
            can_emit,
            ..HostState::default()
        },
    );
    store
        .set_fuel(5_000_000)
        .map_err(|e| WasmError::Wasm(e.to_string()))?;
    let mut linker = Linker::new(&engine);
    linker
        .func_wrap(
            "lorebook",
            "register",
            |mut caller: Caller<HostState>,
             name_ptr: i32,
             name_len: i32,
             desc_ptr: i32,
             desc_len: i32|
             -> i32 {
                if !caller.data().can_register {
                    return -1;
                }
                let Some(memory) = memory(&mut caller) else {
                    return -2;
                };
                let Some(name) = read_string(&memory, &caller, name_ptr, name_len) else {
                    return -3;
                };
                let Some(description) = read_string(&memory, &caller, desc_ptr, desc_len) else {
                    return -4;
                };
                caller
                    .data_mut()
                    .registrations
                    .push(Registration { name, description });
                0
            },
        )
        .map_err(|e| WasmError::Wasm(e.to_string()))?;
    linker
        .func_wrap(
            "lorebook",
            "log",
            |mut caller: Caller<HostState>, ptr: i32, len: i32| {
                let Some(memory) = memory(&mut caller) else {
                    return;
                };
                if let Some(text) = read_string(&memory, &caller, ptr, len) {
                    caller.data_mut().logs.push(text);
                }
            },
        )
        .map_err(|e| WasmError::Wasm(e.to_string()))?;
    linker
        .func_wrap(
            "lorebook",
            "emit",
            |mut caller: Caller<HostState>,
             name_ptr: i32,
             name_len: i32,
             payload_ptr: i32,
             payload_len: i32|
             -> i32 {
                if !caller.data().can_emit {
                    return -1;
                }
                let Some(memory) = memory(&mut caller) else {
                    return -2;
                };
                let Some(name) = read_string(&memory, &caller, name_ptr, name_len) else {
                    return -3;
                };
                let Some(payload) = read_string(&memory, &caller, payload_ptr, payload_len) else {
                    return -4;
                };
                let Ok(payload) = serde_json::from_str::<Value>(&payload) else {
                    return -5;
                };
                caller.data_mut().events.push((name, payload));
                0
            },
        )
        .map_err(|e| WasmError::Wasm(e.to_string()))?;
    // Registration runs before a plugin owns state; the imports must resolve
    // but a plugin that tries to persist during registration gets -1.
    linker
        .func_wrap(
            "lorebook",
            "state_set",
            |_: Caller<HostState>, _: i32, _: i32, _: i32, _: i32| -1_i32,
        )
        .map_err(|e| WasmError::Wasm(e.to_string()))?;
    linker
        .func_wrap(
            "lorebook",
            "state_get",
            |_: Caller<HostState>, _: i32, _: i32, _: i32, _: i32| -1_i32,
        )
        .map_err(|e| WasmError::Wasm(e.to_string()))?;
    linker
        .func_wrap(
            "lorebook",
            "invoke",
            |_: Caller<HostState>, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32| -1_i32,
        )
        .map_err(|e| WasmError::Wasm(e.to_string()))?;
    let instance = linker
        .instantiate_and_start(&mut store, &module)
        .map_err(|e| WasmError::Wasm(e.to_string()))?;
    let register = instance
        .get_typed_func::<(), i32>(&store, "lorebook_register")
        .map_err(|_| WasmError::Wasm("missing export lorebook_register".into()))?;
    let code = register
        .call(&mut store, ())
        .map_err(|e| WasmError::Wasm(format!("lorebook_register: {e}")))?;
    if code != 0 {
        return Err(WasmError::Wasm(format!(
            "lorebook_register failed with {code}"
        )));
    }
    let registrations = store.data().registrations.clone();
    Ok((registrations, store))
}

fn run(
    wasm: &[u8],
    manifest: &Manifest,
    command: &str,
    args: &Value,
    events: &EventBus,
    commands: Arc<CommandRegistry>,
    state_path: Option<&Path>,
) -> Result<Value, CommandError> {
    let engine = engine();
    let module =
        Module::new(&engine, wasm).map_err(|e| CommandError::Handler(format!("wasm: {e}")))?;
    let can_persist = manifest
        .capabilities
        .iter()
        .any(|capability| capability == "state.persist");
    let state = if can_persist {
        load_state(state_path)
    } else {
        std::collections::HashMap::new()
    };
    let mut store = Store::new(
        &engine,
        HostState {
            state,
            state_path: state_path.map(Path::to_path_buf),
            can_register: false,
            can_emit: manifest
                .capabilities
                .iter()
                .any(|capability| capability == "events.emit"),
            can_persist,
            allowed_calls: manifest
                .capabilities
                .iter()
                .filter_map(|capability| capability.strip_prefix("commands.call:"))
                .map(str::to_owned)
                .collect(),
            commands: Some(commands),
            ..HostState::default()
        },
    );
    store
        .set_fuel(5_000_000)
        .map_err(|e| CommandError::Handler(format!("wasm fuel: {e}")))?;
    let mut linker = Linker::new(&engine);
    // Registration is closed after load, but the imports must still resolve.
    linker
        .func_wrap(
            "lorebook",
            "register",
            |_: Caller<HostState>, _: i32, _: i32, _: i32, _: i32| -1_i32,
        )
        .map_err(|e| CommandError::Handler(format!("wasm linker: {e}")))?;
    linker
        .func_wrap(
            "lorebook",
            "log",
            |mut caller: Caller<HostState>, ptr: i32, len: i32| {
                if let Some(memory) = memory(&mut caller) {
                    if let Some(text) = read_string(&memory, &caller, ptr, len) {
                        caller.data_mut().logs.push(text);
                    }
                }
            },
        )
        .map_err(|e| CommandError::Handler(format!("wasm linker: {e}")))?;
    linker
        .func_wrap(
            "lorebook",
            "emit",
            |mut caller: Caller<HostState>,
             name_ptr: i32,
             name_len: i32,
             payload_ptr: i32,
             payload_len: i32|
             -> i32 {
                if !caller.data().can_emit {
                    return -1;
                }
                let Some(memory) = memory(&mut caller) else {
                    return -2;
                };
                let Some(name) = read_string(&memory, &caller, name_ptr, name_len) else {
                    return -3;
                };
                let Some(payload) = read_string(&memory, &caller, payload_ptr, payload_len) else {
                    return -4;
                };
                let Ok(payload) = serde_json::from_str::<Value>(&payload) else {
                    return -5;
                };
                caller.data_mut().events.push((name, payload));
                0
            },
        )
        .map_err(|e| CommandError::Handler(format!("wasm linker: {e}")))?;
    linker
        .func_wrap(
            "lorebook",
            "invoke",
            |mut caller: Caller<HostState>,
             name_ptr: i32,
             name_len: i32,
             args_ptr: i32,
             args_len: i32,
             out_ptr: i32,
             out_cap: i32|
             -> i32 {
                let Some(commands) = caller.data().commands.clone() else {
                    return -1;
                };
                if out_ptr < 0 || out_cap < 0 {
                    return -2;
                }
                let Some(memory) = memory(&mut caller) else {
                    return -2;
                };
                let Some(name) = read_string(&memory, &caller, name_ptr, name_len) else {
                    return -3;
                };
                if !caller
                    .data()
                    .allowed_calls
                    .iter()
                    .any(|pattern| call_pattern_matches(pattern, &name))
                {
                    return -1;
                }
                let Some(args) = read_string(&memory, &caller, args_ptr, args_len) else {
                    return -4;
                };
                let Ok(args) = serde_json::from_str::<Value>(&args) else {
                    return -5;
                };
                let Ok(result) = commands.invoke(&name, args) else {
                    return -1;
                };
                let Ok(bytes) = serde_json::to_vec(&result) else {
                    return -6;
                };
                if bytes.len() + 4 > out_cap as usize {
                    return -7;
                }
                let mut packed = Vec::with_capacity(bytes.len() + 4);
                packed.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                packed.extend_from_slice(&bytes);
                if memory
                    .write(&mut caller, out_ptr as usize, &packed)
                    .is_err()
                {
                    return -2;
                }
                0
            },
        )
        .map_err(|e| CommandError::Handler(format!("wasm linker: {e}")))?;
    linker
        .func_wrap(
            "lorebook",
            "state_set",
            |mut caller: Caller<HostState>,
             key_ptr: i32,
             key_len: i32,
             value_ptr: i32,
             value_len: i32|
             -> i32 {
                if !caller.data().can_persist || caller.data().state_path.is_none() {
                    return -1;
                }
                if !(0..=256).contains(&key_len) || !(0..=65_536).contains(&value_len) {
                    return -2;
                }
                let Some(memory) = memory(&mut caller) else {
                    return -3;
                };
                let Some(key) = read_string(&memory, &caller, key_ptr, key_len) else {
                    return -4;
                };
                let Some(value) = read_string(&memory, &caller, value_ptr, value_len) else {
                    return -5;
                };
                caller.data_mut().state.insert(key, value);
                0
            },
        )
        .map_err(|e| CommandError::Handler(format!("wasm linker: {e}")))?;
    linker
        .func_wrap(
            "lorebook",
            "state_get",
            |mut caller: Caller<HostState>,
             key_ptr: i32,
             key_len: i32,
             out_ptr: i32,
             out_cap: i32|
             -> i32 {
                if !caller.data().can_persist {
                    return -1;
                }
                if !(0..=256).contains(&key_len) || out_ptr < 0 || out_cap < 0 {
                    return -2;
                }
                let Some(memory) = memory(&mut caller) else {
                    return -3;
                };
                let Some(key) = read_string(&memory, &caller, key_ptr, key_len) else {
                    return -4;
                };
                let Some(value) = caller.data().state.get(&key).cloned() else {
                    return -1;
                };
                let needed = 4 + value.len() as i32;
                if needed > out_cap {
                    return -2;
                }
                let mut packed = Vec::with_capacity(needed as usize);
                packed.extend_from_slice(&(value.len() as u32).to_le_bytes());
                packed.extend_from_slice(value.as_bytes());
                if memory
                    .write(&mut caller, out_ptr as usize, &packed)
                    .is_err()
                {
                    return -3;
                }
                0
            },
        )
        .map_err(|e| CommandError::Handler(format!("wasm linker: {e}")))?;
    let instance = linker
        .instantiate_and_start(&mut store, &module)
        .map_err(|e| CommandError::Handler(format!("wasm instantiate: {e}")))?;
    let run = instance
        .get_typed_func::<(i32, i32, i32, i32), i32>(&store, "lorebook_run")
        .map_err(|_| CommandError::Handler("missing export lorebook_run".into()))?;
    let Some(memory) = instance
        .get_export(&store, "memory")
        .and_then(Extern::into_memory)
    else {
        return Err(CommandError::Handler("missing exported memory".into()));
    };
    let name = command.as_bytes();
    let args =
        serde_json::to_vec(args).map_err(|e| CommandError::Handler(format!("arguments: {e}")))?;
    let (name_ptr, args_ptr) = write_pair(&memory, &mut store, name, &args)?;
    let ptr = run
        .call(
            &mut store,
            (
                name_ptr as i32,
                name.len() as i32,
                args_ptr as i32,
                args.len() as i32,
            ),
        )
        .map_err(|e| CommandError::Handler(format!("wasm run ({command}): {e}")))?;
    let state_snapshot = if can_persist {
        Some(store.data().state.clone())
    } else {
        None
    };
    if let Some(state) = state_snapshot {
        save_state(state_path, &state);
    }
    for (name, payload) in std::mem::take(&mut store.data_mut().events) {
        events.emit(&name, payload);
    }
    if ptr == 0 {
        return Ok(Value::Null);
    }
    if ptr < 0 {
        return Err(CommandError::Handler(format!(
            "plugin {} returned error {ptr}",
            manifest.id
        )));
    }
    let result = read_packed(&memory, &store, ptr as usize)?;
    serde_json::from_slice(&result)
        .map_err(|e| CommandError::Handler(format!("plugin result is not JSON: {e}")))
}

fn write_pair(
    memory: &Memory,
    store: &mut Store<HostState>,
    name: &[u8],
    args: &[u8],
) -> Result<(usize, usize), CommandError> {
    let name_ptr = 1024usize;
    let args_ptr = name_ptr + name.len();
    memory
        .write(&mut *store, name_ptr, name)
        .map_err(|e| CommandError::Handler(format!("wasm memory (name): {e}")))?;
    memory
        .write(&mut *store, args_ptr, args)
        .map_err(|e| CommandError::Handler(format!("wasm memory (args): {e}")))?;
    Ok((name_ptr, args_ptr))
}

fn read_packed(
    memory: &Memory,
    store: &Store<HostState>,
    ptr: usize,
) -> Result<Vec<u8>, CommandError> {
    let mut length = [0u8; 4];
    memory
        .read(store, ptr, &mut length)
        .map_err(|e| CommandError::Handler(format!("wasm result length: {e}")))?;
    let length = u32::from_le_bytes(length) as usize;
    if length > 1024 * 1024 {
        return Err(CommandError::Handler("plugin result exceeds 1 MiB".into()));
    }
    let mut bytes = vec![0u8; length];
    memory
        .read(store, ptr + 4, &mut bytes)
        .map_err(|e| CommandError::Handler(format!("wasm result: {e}")))?;
    Ok(bytes)
}

fn load_state(path: Option<&Path>) -> std::collections::HashMap<String, String> {
    let Some(path) = path else {
        return std::collections::HashMap::new();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_state(path: Option<&Path>, state: &std::collections::HashMap<String, String>) {
    let Some(path) = path else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(state) {
        let _ = std::fs::write(path, text);
    }
}

fn call_pattern_matches(pattern: &str, name: &str) -> bool {
    pattern == name
        || pattern
            .strip_suffix('*')
            .is_some_and(|prefix| !prefix.is_empty() && name.starts_with(prefix))
}

fn memory(caller: &mut Caller<HostState>) -> Option<Memory> {
    caller.get_export("memory").and_then(Extern::into_memory)
}

fn read_string(memory: &Memory, caller: &Caller<HostState>, ptr: i32, len: i32) -> Option<String> {
    if ptr < 0 || len < 0 {
        return None;
    }
    let mut bytes = vec![0u8; len as usize];
    memory.read(caller, ptr as usize, &mut bytes).ok()?;
    String::from_utf8(bytes).ok()
}

#[derive(Debug, thiserror::Error)]
pub enum WasmError {
    #[error("manifest: {0}")]
    Manifest(String),
    #[error("wasm: {0}")]
    Wasm(String),
    #[error("capability: {0}")]
    Capability(String),
}

/// A plugin directory layout helper: `<id>.wasm` + `<id>.toml`.
pub fn plugin_paths(dir: &Path, id: &str) -> (PathBuf, PathBuf) {
    (
        dir.join(format!("{id}.wasm")),
        dir.join(format!("{id}.toml")),
    )
}

/// `$XDG_DATA_HOME/lorebook/plugins`, falling back to
/// `$HOME/.local/share/lorebook/plugins`.
pub fn default_plugin_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        })?;
    Some(base.join("lorebook").join("plugins"))
}

/// A read-only view of one installed WASM plugin. The catalog does not
/// instantiate modules; the host does that separately, so a broken module is
/// still visible here instead of disappearing from the settings screen.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub capabilities: Vec<String>,
    pub path: String,
    pub module: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PluginList {
    pub plugins: Vec<PluginSummary>,
    pub errors: Vec<String>,
}

/// Scan a plugin directory for `*.toml` manifests and the matching `*.wasm`.
/// A malformed manifest is reported as an error, not silently skipped.
pub fn scan_plugins(dir: &Path) -> PluginList {
    let mut plugins = Vec::new();
    let mut errors = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return PluginList { plugins, errors };
    };
    let mut manifests: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
        })
        .collect();
    manifests.sort();
    for path in manifests {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                errors.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        match toml::from_str::<Manifest>(&text) {
            Ok(manifest) => {
                let wasm = path.with_extension("wasm");
                plugins.push(PluginSummary {
                    id: manifest.id,
                    name: manifest.name,
                    version: manifest.version,
                    capabilities: manifest.capabilities,
                    path: path.display().to_string(),
                    module: wasm.is_file(),
                });
            }
            Err(error) => errors.push(format!("{}: {error}", path.display())),
        }
    }
    PluginList { plugins, errors }
}

/// Registers `plugins.list` so the desktop can show installed plugins without
/// a second filesystem API. `dir` is explicit for tests; production uses
/// [`default_plugin_dir`].
#[derive(Default)]
pub struct CatalogPlugin {
    dir: Option<PathBuf>,
}

impl CatalogPlugin {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
        }
    }
}

impl Plugin for CatalogPlugin {
    fn name(&self) -> &'static str {
        "lorebook.wasm.catalog"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["commands"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let commands = ctx.require::<CommandRegistry>("commands")?;
        let dir = self.dir.clone();
        commands
            .register(
                CommandSpec::new("plugins.list", "List installed WASM plugins"),
                move |_invocation| {
                    let dir = dir
                        .clone()
                        .or_else(default_plugin_dir)
                        .ok_or_else(|| CommandError::Handler("no plugin directory".into()))?;
                    serde_json::to_value(scan_plugins(&dir))
                        .map_err(|e| CommandError::Handler(format!("plugins: {e}")))
                },
            )
            .map_err(|e| KernelError::PluginFailed {
                plugin: "lorebook.wasm.catalog",
                message: e.to_string(),
            })?;
        Ok(())
    }
}
