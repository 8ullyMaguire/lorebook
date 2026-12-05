//! Guest SDK for Lorebook WASM plugins.
//!
//! The host owns capabilities and verification. This crate only turns the
//! small `lorebook` ABI into ordinary Rust values, and deliberately exposes no
//! filesystem or network API.

use serde_json::Value;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub name: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginError {
    InvalidArgs(String),
    Host(String),
    State(String),
    Unsupported(String),
}

impl fmt::Display for PluginError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgs(message) => write!(formatter, "invalid arguments: {message}"),
            Self::Host(message) => write!(formatter, "host call failed: {message}"),
            Self::State(message) => write!(formatter, "plugin state failed: {message}"),
            Self::Unsupported(message) => write!(formatter, "unsupported: {message}"),
        }
    }
}

impl std::error::Error for PluginError {}

/// The host surface a guest may use. Implementations decide whether a call is
/// granted; the SDK never bypasses the manifest.
pub trait Host {
    fn call(&mut self, name: &str, args: &Value) -> Result<Value, PluginError>;
    fn state_get(&mut self, key: &str) -> Result<Option<String>, PluginError>;
    fn state_set(&mut self, key: &str, value: &str) -> Result<(), PluginError>;
    fn log(&mut self, message: &str);
}

pub trait GuestPlugin: 'static {
    fn id() -> &'static str;
    fn commands() -> Vec<Command>;
    fn run(command: &str, args: Value, host: &mut dyn Host) -> Result<Value, PluginError>;
}

pub fn required_str(args: &Value, name: &str) -> Result<String, PluginError> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| PluginError::InvalidArgs(format!("`{name}` must be a string")))
}

pub fn optional_str(args: &Value, name: &str) -> Option<String> {
    args.get(name).and_then(Value::as_str).map(str::to_owned)
}

pub fn required_i64(args: &Value, name: &str) -> Result<i64, PluginError> {
    args.get(name)
        .and_then(Value::as_i64)
        .ok_or_else(|| PluginError::InvalidArgs(format!("`{name}` must be an integer")))
}

pub fn optional_i64(args: &Value, name: &str) -> Option<i64> {
    args.get(name).and_then(Value::as_i64)
}

pub fn optional_bool(args: &Value, name: &str) -> bool {
    args.get(name).and_then(Value::as_bool).unwrap_or(false)
}

pub fn required_array<'a>(args: &'a Value, name: &str) -> Result<&'a Vec<Value>, PluginError> {
    args.get(name)
        .and_then(Value::as_array)
        .ok_or_else(|| PluginError::InvalidArgs(format!("`{name}` must be an array")))
}

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "lorebook")]
extern "C" {
    fn register(name_ptr: i32, name_len: i32, desc_ptr: i32, desc_len: i32) -> i32;
    fn log(ptr: i32, len: i32);
    fn state_set(key_ptr: i32, key_len: i32, value_ptr: i32, value_len: i32) -> i32;
    fn state_get(key_ptr: i32, key_len: i32, out_ptr: i32, out_cap: i32) -> i32;
    fn invoke(
        name_ptr: i32,
        name_len: i32,
        args_ptr: i32,
        args_len: i32,
        out_ptr: i32,
        out_cap: i32,
    ) -> i32;
}

#[cfg(target_arch = "wasm32")]
fn host_log(message: &str) {
    // The host reads the bytes before this call returns.
    let bytes = message.as_bytes().to_vec();
    let ptr = bytes.as_ptr() as usize as i32;
    let len = bytes.len() as i32;
    std::mem::forget(bytes);
    unsafe { log(ptr, len) }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_log(_message: &str) {}

#[cfg(target_arch = "wasm32")]
fn host_register(name: &str, description: &str) -> i32 {
    let name = name.as_bytes().to_vec();
    let description = description.as_bytes().to_vec();
    let name_ptr = name.as_ptr() as usize as i32;
    let name_len = name.len() as i32;
    let desc_ptr = description.as_ptr() as usize as i32;
    let desc_len = description.len() as i32;
    std::mem::forget(name);
    std::mem::forget(description);
    unsafe { register(name_ptr, name_len, desc_ptr, desc_len) }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_register(_name: &str, _description: &str) -> i32 {
    -1
}

#[cfg(target_arch = "wasm32")]
fn packed_output(capacity: usize) -> (i32, i32) {
    let mut buffer: Vec<u8> = Vec::with_capacity(capacity.max(4));
    let ptr = buffer.as_mut_ptr() as usize as i32;
    // The host writes into this allocation before the guest reads it.
    std::mem::forget(buffer);
    (ptr, capacity.max(4) as i32)
}

#[cfg(target_arch = "wasm32")]
fn read_packed(ptr: i32, capacity: i32) -> Result<Vec<u8>, PluginError> {
    if ptr <= 0 || capacity < 4 {
        return Err(PluginError::Host("invalid packed output".into()));
    }
    let header = unsafe { std::slice::from_raw_parts(ptr as *const u8, 4) };
    let length = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    if length + 4 > capacity as usize {
        return Err(PluginError::Host("packed output exceeds capacity".into()));
    }
    Ok(unsafe { std::slice::from_raw_parts((ptr + 4) as *const u8, length) }.to_vec())
}

#[cfg(target_arch = "wasm32")]
fn host_call(name: &str, args: &Value) -> Result<Value, PluginError> {
    let name = name.as_bytes().to_vec();
    let args = serde_json::to_vec(args)
        .map_err(|error| PluginError::Host(format!("arguments: {error}")))?;
    let (out_ptr, out_cap) = packed_output(1024 * 1024 + 4);
    let name_ptr = name.as_ptr() as usize as i32;
    let name_len = name.len() as i32;
    let args_ptr = args.as_ptr() as usize as i32;
    let args_len = args.len() as i32;
    std::mem::forget(name);
    std::mem::forget(args);
    let code = unsafe { invoke(name_ptr, name_len, args_ptr, args_len, out_ptr, out_cap) };
    if code != 0 {
        return Err(PluginError::Host(format!("invoke returned {code}")));
    }
    let bytes = read_packed(out_ptr, out_cap)?;
    serde_json::from_slice(&bytes).map_err(|error| PluginError::Host(format!("result: {error}")))
}

#[cfg(not(target_arch = "wasm32"))]
fn host_call(_name: &str, _args: &Value) -> Result<Value, PluginError> {
    Err(PluginError::Unsupported("host calls need wasm32".into()))
}

#[cfg(target_arch = "wasm32")]
fn host_state_get(key: &str) -> Result<Option<String>, PluginError> {
    let key = key.as_bytes().to_vec();
    let (out_ptr, out_cap) = packed_output(65_536 + 4);
    let key_ptr = key.as_ptr() as usize as i32;
    let key_len = key.len() as i32;
    std::mem::forget(key);
    let code = unsafe { state_get(key_ptr, key_len, out_ptr, out_cap) };
    match code {
        0 => {
            let bytes = read_packed(out_ptr, out_cap)?;
            String::from_utf8(bytes)
                .map(Some)
                .map_err(|error| PluginError::State(error.to_string()))
        }
        -1 => Ok(None),
        other => Err(PluginError::State(format!("state_get returned {other}"))),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_state_get(_key: &str) -> Result<Option<String>, PluginError> {
    Err(PluginError::Unsupported("state needs wasm32".into()))
}

#[cfg(target_arch = "wasm32")]
fn host_state_set(key: &str, value: &str) -> Result<(), PluginError> {
    let key = key.as_bytes().to_vec();
    let value = value.as_bytes().to_vec();
    let key_ptr = key.as_ptr() as usize as i32;
    let key_len = key.len() as i32;
    let value_ptr = value.as_ptr() as usize as i32;
    let value_len = value.len() as i32;
    std::mem::forget(key);
    std::mem::forget(value);
    let code = unsafe { state_set(key_ptr, key_len, value_ptr, value_len) };
    if code == 0 {
        Ok(())
    } else {
        Err(PluginError::State(format!("state_set returned {code}")))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_state_set(_key: &str, _value: &str) -> Result<(), PluginError> {
    Err(PluginError::Unsupported("state needs wasm32".into()))
}

/// The host implementation used by an exported guest module.
pub struct WasmHost;

impl Host for WasmHost {
    fn call(&mut self, name: &str, args: &Value) -> Result<Value, PluginError> {
        host_call(name, args)
    }

    fn state_get(&mut self, key: &str) -> Result<Option<String>, PluginError> {
        host_state_get(key)
    }

    fn state_set(&mut self, key: &str, value: &str) -> Result<(), PluginError> {
        host_state_set(key, value)
    }

    fn log(&mut self, message: &str) {
        host_log(message);
    }
}

/// Allocate a guest buffer for the host. The allocation is intentionally
/// leaked: the host consumes it during the current invocation.
pub fn alloc(length: i32) -> i32 {
    if length < 0 {
        return 0;
    }
    let mut buffer = Vec::<u8>::with_capacity(length.max(1) as usize);
    let pointer = buffer.as_mut_ptr() as usize as i32;
    std::mem::forget(buffer);
    pointer
}

fn packed_bytes(value: &Value) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(value).ok()?;
    let mut packed = Vec::with_capacity(bytes.len() + 4);
    packed.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    packed.extend_from_slice(&bytes);
    Some(packed)
}

fn pack(value: &Value) -> i32 {
    let Some(mut packed) = packed_bytes(value) else {
        return -1;
    };
    let pointer = packed.as_mut_ptr() as usize as i32;
    std::mem::forget(packed);
    pointer
}

fn read_input(pointer: i32, length: i32) -> Result<Vec<u8>, PluginError> {
    if pointer < 0 || length < 0 {
        return Err(PluginError::InvalidArgs("negative input range".into()));
    }
    Ok(unsafe { std::slice::from_raw_parts(pointer as *const u8, length as usize) }.to_vec())
}

/// Register every command declared by a guest plugin.
pub fn register_plugin<P: GuestPlugin>() -> i32 {
    for command in P::commands() {
        let code = host_register(command.name, command.description);
        if code != 0 {
            return code;
        }
    }
    0
}

/// Run one command and return a packed JSON result pointer.
pub fn run<P: GuestPlugin>(name_ptr: i32, name_len: i32, args_ptr: i32, args_len: i32) -> i32 {
    let result = (|| {
        let name = String::from_utf8(read_input(name_ptr, name_len)?)
            .map_err(|error| PluginError::InvalidArgs(error.to_string()))?;
        let args: Value = serde_json::from_slice(&read_input(args_ptr, args_len)?)
            .map_err(|error| PluginError::InvalidArgs(format!("arguments: {error}")))?;
        let mut host = WasmHost;
        P::run(&name, args, &mut host)
    })();
    match result {
        Ok(value) => pack(&value),
        Err(error) => {
            host_log(&error.to_string());
            -1
        }
    }
}

/// Generate the three exports required by the Lorebook WASM host.
#[macro_export]
macro_rules! export_plugin {
    ($plugin:ty) => {
        #[no_mangle]
        pub extern "C" fn lorebook_register() -> i32 {
            $crate::register_plugin::<$plugin>()
        }

        #[no_mangle]
        pub extern "C" fn lorebook_run(
            name_ptr: i32,
            name_len: i32,
            args_ptr: i32,
            args_len: i32,
        ) -> i32 {
            $crate::run::<$plugin>(name_ptr, name_len, args_ptr, args_len)
        }

        #[no_mangle]
        pub extern "C" fn lorebook_alloc(length: i32) -> i32 {
            $crate::alloc(length)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct FakeHost {
        calls: Vec<(String, Value)>,
        state: std::collections::HashMap<String, String>,
    }

    impl Host for FakeHost {
        fn call(&mut self, name: &str, args: &Value) -> Result<Value, PluginError> {
            self.calls.push((name.to_owned(), args.clone()));
            Ok(json!({"ok": true}))
        }

        fn state_get(&mut self, key: &str) -> Result<Option<String>, PluginError> {
            Ok(self.state.get(key).cloned())
        }

        fn state_set(&mut self, key: &str, value: &str) -> Result<(), PluginError> {
            self.state.insert(key.to_owned(), value.to_owned());
            Ok(())
        }

        fn log(&mut self, _message: &str) {}
    }

    #[test]
    fn argument_helpers_reject_the_wrong_shape() {
        assert_eq!(required_str(&json!({"name": "x"}), "name").unwrap(), "x");
        assert!(required_i64(&json!({"id": "x"}), "id").is_err());
        assert!(required_array(&json!({}), "books").is_err());
    }

    #[test]
    fn packed_results_round_trip_json() {
        let packed = packed_bytes(&json!({"ok": true})).unwrap();
        let length = u32::from_le_bytes([packed[0], packed[1], packed[2], packed[3]]) as usize;
        assert_eq!(length + 4, packed.len());
        assert_eq!(
            serde_json::from_slice::<Value>(&packed[4..]).unwrap(),
            json!({"ok": true})
        );
        assert_ne!(pack(&json!({"ok": true})), -1);
    }

    #[test]
    fn a_fake_host_records_calls_and_state() {
        let mut host = FakeHost {
            calls: Vec::new(),
            state: std::collections::HashMap::new(),
        };
        assert_eq!(
            host.call("core.ping", &json!({})).unwrap(),
            json!({"ok": true})
        );
        host.state_set("k", "v").unwrap();
        assert_eq!(host.state_get("k").unwrap(), Some("v".into()));
        assert_eq!(host.calls.len(), 1);
    }
}
