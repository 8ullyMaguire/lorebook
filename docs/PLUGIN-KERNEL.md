# Lorebook — Plugin kernel

**Status:** implemented foundation, 2026-12-05. Crate:
`crates/lorebook-kernel`. Tests: `cargo test -p lorebook-kernel --test kernel`
(17 passing). This document owns the plugin architecture; `docs/ROADMAP.md` owns
the stage order and `docs/SPECIFICATION.md` owns the data model.

## 1. Why a kernel and not a plugin folder

A normal plugin system has a host process and a registry. That is enough for a
code editor, where installing a plugin is followed by a reload. It is not enough
for a library manager that is supposed to be reshaped by its users, and it is
certainly not enough for an agent that may install and replace its own tools.

The Cordis model — the runtime behind DeepSeek Harness and Koishi — names the
two properties that are missing:

- **Temporal composability:** a component can be removed, and every change it
  made is reverted, without restarting the host. Every write to shared state is
  paired with an inverse, and the inverses run in reverse order.
- **Spatial composability:** a component declares what it needs. It stays
  inactive until those needs exist. When a provider is removed, its dependents
  are deactivated first, deepest first, before the provider disappears.

Lorebook adopts both. The kernel is deliberately small: it is a dependency
graph, a service table, and a stack of disposers. It is not a library manager
and it knows nothing about Calibre.

## 2. The shape

```
                    +-----------------------------+
                    |          Kernel             |
                    |  plugins + services + graph |
                    +--------------+--------------+
                                   |
              +--------------------+--------------------+
              |                    |                    |
       lorebook.core        lorebook.library      lorebook.scan
       commands/events      open Library          scan/dedupe/inbox
       config               (calibre)             (files, parser)
              |                    |                    |
              +----------+---------+----------+---------+
                         |                    |
                   Tauri IPC / CLI       WASM host (R5)
```

Every box is a plugin. The core box is not special: it is loaded through the
same `Plugin` trait and can be replaced by another plugin that provides
`commands`, `events` and `config`.

### 2.1 `Plugin`

```rust
pub trait Plugin: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    fn dependencies(&self) -> &'static [ServiceName] { &[] }
    fn provides(&self) -> &'static [ServiceName] { &[] }
    fn apply(&self, ctx: &Context) -> Result<(), KernelError>;
}
```

- `dependencies` is a coeffect declaration: services that must exist before
  `apply` runs.
- `provides` is a promise used for duplicate detection and cycle detection
  **before** `apply` runs. A plugin may not publish a service it did not
  declare.
- `apply` publishes services and registers effects. It runs once per
  activation, not once per process.

### 2.2 `Context`

`Context` is a per-activation handle, not a handle to the whole kernel. It is
valid only inside `apply`.

```rust
ctx.provide("commands", CommandRegistry::new())?;   // declared service
let commands = ctx.require::<CommandRegistry>("commands")?;
commands.register(spec, handler)?;
ctx.effect(move || { commands.unregister("my.command"); });
```

- `provide` is a write to shared state. It is rejected unless the name is in
  `provides`.
- `inject` returns `Option<Arc<T>>`; `require` returns a typed error.
- `effect` registers a disposer. Effects run LIFO on deactivation; if `apply`
  returns an error after registering effects, they run immediately.

### 2.3 `Kernel`

`Kernel::load` inserts the plugin and reconciles. A plugin with unsatisfied
dependencies stays `Loaded` and does nothing. When a provider appears, the
kernel activates it and then every newly ready dependent.

`Kernel::unload` deactivates the dependency subtree first, then the plugin.
Services disappear with their provider; effects remove commands, listeners,
config defaults and anything else the plugin registered. No restart.

The kernel refuses duplicate plugin names, duplicate services, undeclared
services, type mismatches, and dependency cycles. A plugin that fails to apply
is reverted and not left half-loaded.

## 3. The core plugin

`CorePlugin` (`crates/lorebook-kernel/src/core_plugin.rs`) provides:

| Service | Type | Purpose |
|---|---|---|
| `commands` | `CommandRegistry` | Stable command ids, specs, handlers, invocation; the one action surface |
| `events` | `EventBus` | Sync in-process events; listeners are effects |
| `config` | `ConfigStore` | Plugin defaults below explicit user values; defaults are effects |

It registers two commands as proof and as a health check:

- `core.ping` → `{"pong": true}`
- `core.commands` → the current command list

The Tauri shell loads `CorePlugin`, `LibraryPlugin` and `ScanPlugin` at startup
and exposes `kernel_commands` and `kernel_invoke`. `lorebook.library` provides
`LibraryService` and the seven `library.*` commands; `lorebook.scan` declares the
`library` dependency and provides `scan.*`. Unloading core deactivates the whole
chain, which is the test that the top of the graph is not special. Every Tauri
library and scan command is now a one-line adapter over a command id.

## 4. Rules for plugin authors

1. **Declare exactly what you provide.** `provides` is a contract. A provide
   that is not declared is a bug, not a convenience.
2. **Every registration is an effect.** Commands, event listeners, config
   defaults, custom search fields, format handlers, view components — if it
   survives `apply`, it has a disposer.
3. **No static registries.** A `static Mutex<HashMap<...>>` is a second kernel
   that cannot be unloaded. Services live in the service table and die with
   their plugin.
4. **Depend on services, not on crate names.** A plugin may use the shared
   domain types (`lorebook-core`), but it must not call another plugin's module
   directly. If it needs the library, it injects `library`; if it needs to act,
   it injects `commands`.
5. **Actions are commands.** A UI button, a CLI subcommand, a keybinding and an
   action-chain step all resolve to the same command id and arguments. A
   feature that cannot be invoked as a command is not finished.
6. **Dependencies must be acyclic.** The kernel reports the cycle by name and
   does not activate either side.
7. **The core is replaceable.** No application code may check for the string
   `lorebook.core`; it checks for the services it needs. That is what makes a
   replacement core possible.
8. **A failed apply is not a crash.** Return the error; the kernel reverts the
   effects and keeps running.

## 5. What is deliberately not here yet

- **Native dylib loading.** Built-in plugins are compiled in. Dynamic native
  loading is a platform-specific, unsafe surface and is not needed to prove the
  model.
- **Async activation.** `apply` is synchronous and must not block. Long work
  belongs in commands or a background job service, not in activation.
- **A reactive UI layer.** The UI consumes the command/event surface; it does
  not observe the kernel's internals.

## 5.1 The WASM host

`lorebook-wasm` adapts a `.wasm` module plus `<id>.toml` manifest to the same
`Plugin` trait. The manifest grants capabilities; the host import checks them at
every call. Commands must live under the plugin id's namespace. Each invocation
gets a fresh store and 5,000,000 fuel. `commands.register`, `events.emit`,
`state.persist` and scoped `commands.call:<pattern>` are the grantable surface;
there is no filesystem or network import.

`CatalogPlugin` owns the settings path: `plugins.list`,
`plugins.install_bundled`, `plugins.reload` and `plugins.uninstall`. The app
embeds ten first-party artifacts and writes them atomically on install. The
catalog reports both module presence and kernel activation state. A successful
load registers a disposer for every command, so unload/reload cannot leave a
duplicate registration behind.

The ten modules are `duplicate-audit`, `count-pages`, `quality-check`,
`extract-isbn`, `reading-list`, `clean-metadata`, `author-book-count`,
`manage-series`, `import-list` and `reading-goal`. They are Lorebook-native
reimplementations of the jobs of popular Calibre plugins, not binary-compatible
Calibre plugins.

**Open trust policy.** The bundled ten are trusted by construction. There is no
file or network capability set, no plugin signing/allowlist, and no UI for
granting capabilities. CI rebuilds the WASM and runs the bundled host test, but
it does not byte-compare committed artifacts across runners; a pinned container
or checksum manifest is still needed to guarantee that the embedded bundle is
current.

## 6. Tests that pin the contract

`crates/lorebook-kernel/tests/kernel.rs`:

| Test | Property |
|---|---|
| `core_is_a_plugin_and_provides_commands_events_and_config` | The core is loaded like any plugin; commands, events and config work |
| `a_plugin_command_disappears_when_the_plugin_is_unloaded` | Command registration is an effect |
| `effects_revert_in_lifo_order` | Temporal composability |
| `a_dependent_waits_for_its_service_and_is_reverted_before_the_provider` | Spatial composability and deactivation order |
| `duplicate_service_registration_is_refused_and_rolls_the_plugin_back` | Duplicate detection and rollback |
| `a_dependency_cycle_is_reported_without_activating_either_plugin` | Cycle detection |
| `a_service_type_mismatch_is_an_error_not_a_panic` | Typed services fail cleanly |
| `a_failed_apply_runs_the_effects_it_registered` | Failed `apply` leaves nothing behind |
| `a_plugin_cannot_provide_a_service_it_did_not_declare` | `provides` is enforced |
| `a_kernel_without_core_keeps_dependents_loaded_and_inactive` | Removing the core degrades gracefully |
| `a_replacement_core_activates_dependents` | A replacement core reactivates the graph |
| `core_can_be_unloaded_and_reinstalled` | The core is replaceable like any plugin |
| `unloading_core_removes_services_and_commands` | No stale services/commands survive |
| `a_runtime_plugin_name_can_be_unloaded` | Runtime ids route through `unload_name` |

Mutation check: reversing the effect loop (`rev()` removed) makes
`effects_revert_in_lifo_order` fail with `left: ["first", "second"]`. That is
the evidence the test is not decorative.

## 7. Migration order

1. **P0 (done):** kernel, core plugin, Tauri command surface.
2. **R0 (done 2026-12-05):** scan/parser/dedupe/inbox/import/locate wire;
   `lorebook.library` owns the open library, `lorebook.scan` depends on it, and
   every Tauri library/scan command is an adapter over a command id.
3. **R1:** extract metadata through `lorebook.extract`; the remaining R1
   subsystems become plugins. New actions register into the kernel; no new
   global state.
4. **R3:** command palette, keymaps, profiles and views read the command
   registry and config store; no new global state.
5. **R5:** WASM host loads external plugins into the same `Plugin` contract;
   capabilities are checked at the host boundary.

## 8. Decision log

- **Kernel first, not a plugin host in R5.** The built-in core has to be a
  plugin from the first commit, or the plugin API will be shaped around
  built-ins that never used it. External WASM stays R5.
- **Declared `provides`.** Without it, cycle detection can only see services of
  already-active plugins, which is exactly the case where the cycle has already
  done damage. A static declaration is cheap and makes the graph checkable
  before activation.
- **Synchronous, in-process effects.** The desktop does not need distributed
  transactions. Effects are undo closures, not a journal; the Calibre write
  journal is a separate concern.
- **No plugin event bus in the kernel.** Events are a core service because
  plugins need them; the kernel itself does not emit. This keeps the kernel
  from becoming a second application bus.
