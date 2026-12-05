# Plan: release validator, updater UI, core proof, and ten plugins

Date: 2026-12-05
Spec: `docs/spec/2026-12-05-release-plugin-ecosystem.md`
Branch: `m3-2-dedupe`

This plan is ordered by dependency. Each card ends with a command and its
expected output. Run targeted tests while implementing; run the full workspace
and UI gates once at the end.

## 0. Preconditions and symbol checks

Run before editing:

```
cd /home/alvaro/code-local/rust/lorebook
git status --short
grep -n "pub fn unload\|pub fn load\|pub struct Kernel" crates/lorebook-kernel/src/lib.rs
grep -n "fn write_pair\|lorebook_run\|lorebook_register" crates/lorebook-wasm/src/lib.rs
grep -n "CatalogPlugin\|plugins.list" crates/lorebook-wasm/src/lib.rs
grep -n "tauri_plugin_updater\|invoke_handler" src-tauri/src/lib.rs
```

Expected: a clean tree; `Kernel::load`, `Kernel::unload`, `write_pair`,
`lorebook_run`, `CatalogPlugin`, `plugins.list`, and the updater plugin are
present. If any symbol is absent, stop and update this plan before coding.

## 1. Release manifest validator (RED → GREEN → mutation)

### 1.1 Files

- `tools/validate-latest.mjs` — pure validator plus CLI.
- `tests/release-manifest.test.ts` — Node tests for the pure validator.
- `.github/workflows/ci.yml` — validator and publish jobs.

### 1.2 Contract

`validateManifest(manifest, assets, options)` returns a list of human-readable
errors. It must reject:

- a missing `version`, `platforms`, or required platform key;
- a platform entry without a string `url` or `signature`;
- a URL whose decoded basename is not an uploaded asset;
- an uploaded asset with size 0;
- a missing `<asset>.sig` upload;
- a signature file whose content differs from the manifest signature;
- a manifest version that does not equal the tag without its leading `v`.

Required keys are exactly:

```
linux-x86_64
darwin-aarch64
windows-x86_64
```

The CLI accepts `--manifest`, `--assets`, `--tag`, and `--downloaded`. It reads
`latest.json`, the `gh release view --json assets` JSON, and downloaded `.sig`
files. It exits 1 and prints every error; it never publishes.

### 1.3 RED

Add tests first. The initial command must fail because the module does not
exist:

```
node --test tests/release-manifest.test.ts
```

Expected: `ERR_MODULE_NOT_FOUND` for `tools/validate-latest.mjs`.

### 1.4 GREEN

Implement the pure function with no dependencies. The asset list shape is the
GitHub CLI shape:

```
{ "name": "Lorebook_0.1.0_amd64.AppImage", "size": 120068600, "url": "..." }
```

Use `decodeURIComponent(new URL(url).pathname.split('/').pop())` for the asset
name. Compare signature text after trimming one trailing newline only; do not
normalise interior bytes.

Expected:

```
node --test tests/release-manifest.test.ts
# tests 6, pass 6, fail 0
```

### 1.5 Mutation

Remove `linux-x86_64` from a valid fixture and require the validator to fail;
remove one `.sig` asset and require a second failure. Restore the fixture and
require green. A validator that accepts either mutation is not a gate.

### 1.6 CI wiring

Add jobs after the existing `release` matrix:

```
validate-release:
  if: startsWith(github.ref, 'refs/tags/v')
  needs: release
  permissions: { contents: read }
  runs-on: ubuntu-latest
  steps:
    - checkout
    - setup-node 22
    - gh release view "$GITHUB_REF_NAME" --repo "$GITHUB_REPOSITORY" --json assets > /tmp/assets.json
    - gh release download "$GITHUB_REF_NAME" --repo "$GITHUB_REPOSITORY" --pattern latest.json --pattern '*.sig' --dir /tmp/release
    - node tools/validate-latest.mjs --manifest /tmp/release/latest.json --assets /tmp/assets.json --tag "$GITHUB_REF_NAME" --downloaded /tmp/release

publish-release:
  if: startsWith(github.ref, 'refs/tags/v')
  needs: validate-release
  permissions: { contents: write }
  runs-on: ubuntu-latest
  steps:
    - gh release edit "$GITHUB_REF_NAME" --repo "$GITHUB_REPOSITORY" --draft=false
    - gh api repos/$GITHUB_REPOSITORY/releases/latest --jq .tag_name
```

The publish job must not run when validation fails. Do not add a second
`tauri-action` invocation.

## 2. In-app updater (RED → GREEN → live round trip)

### 2.1 Files

- `ui/package.json` and `ui/pnpm-lock.yaml` — add
  `@tauri-apps/plugin-updater` at the version matching the Rust crate.
- `src-tauri/capabilities/default.json` — add `updater:default` and correct the
  description.
- `ui/src/lib/update-state.ts` — pure state machine.
- `ui/src/lib/updater.ts` — thin Tauri wrapper.
- `ui/src/routes/+page.svelte` — settings/update panel.
- `src-tauri/src/lib.rs` — `restart_app` command and handler registration.
- `tests/update-state.test.ts` — deterministic state tests.

### 2.2 State contract

States are `idle`, `checking`, `available`, `downloading`, `installed`,
`up-to-date`, and `error`. `available` carries `version`, `currentVersion`,
`notes`, and `date`. `downloading` carries `downloaded` and `total`. The pure
reducer must reject an install transition unless an update is available.

### 2.3 RED

Write `tests/update-state.test.ts` before the module. Expected first failure is
`ERR_MODULE_NOT_FOUND` for `ui/src/lib/update-state.ts`.

### 2.4 GREEN

Implement the reducer and wrapper. The wrapper uses:

```
import { check } from '@tauri-apps/plugin-updater';
const update = await check();
await update.downloadAndInstall((event) => { /* Started/Progress/Finished */ });
await invoke('restart_app');
```

The wrapper must retain the `Update` object only in memory; do not persist a
resource id or download bytes in localStorage. The UI must show an error when
`check()` rejects, including the pre-release 404 case.

Expected:

```
node --test tests/update-state.test.ts
# tests 5, pass 5, fail 0
```

### 2.5 Rust command

Add:

```
#[tauri::command]
fn restart_app(app: tauri::AppHandle) {
    app.restart();
}
```

Register it in `generate_handler!`. The command is intentionally a thin
adapter; the updater plugin performs verification and installation.

### 2.6 Live verification

After the release is published, build/install the previous artifact if one is
available, open Settings → Updates, check, install, and restart. If no previous
installed artifact exists, verify `check()` against the published manifest and
record that the install round trip is unverified rather than claiming it.

## 3. Reproducibility measurement and decision

### 3.1 Files

- `tools/reproducible-build.sh`
- `docs/DISTRIBUTION.md`
- `docs/REMAINING.md`
- `docs/ROADMAP.md`

### 3.2 Script contract

The script must:

1. refuse a dirty tree;
2. derive `SOURCE_DATE_EPOCH` from `git log -1 --format=%ct`;
3. use two distinct target directories;
4. set `RUSTFLAGS` with `--remap-path-prefix` for the repository, Cargo home,
   and both target roots;
5. build the UI once and the release binary twice;
6. print both SHA-256 values and compare them;
7. exit 0 only for equal hashes, otherwise exit 1 with the two values.

Run it once. Do not reuse a target directory or call `cargo clean` between
builds as a substitute for distinct roots.

### 3.3 Decision

If equal, add a tag/push reproducibility job and document binary-only scope.
If unequal, record both hashes and the reason, remove the open checklist gate,
and write “pinned inputs, not bit-reproducible” in the distribution docs. Do
not leave a vague “reproducible check open” row after the measurement.

## 4. Calibre sync boundary

No protocol code is added. Update `docs/REMAINING.md`, `docs/ROADMAP.md`, and
`docs/DISTRIBUTION.md` to say:

- Calibre exposes OPDS/content-server surfaces, not a documented two-way
  desktop sync protocol;
- Lorebook ships read-only OPDS deliberately;
- a future Lorebook sync protocol would be a separate product surface, not
  Calibre compatibility.

The proving command remains:

```
calibredb --help | grep -ci sync
# 0
```

## 5. Core-plugin proof

### 5.1 Files

- `crates/lorebook-kernel/tests/kernel.rs`
- `crates/lorebook-kernel/src/lib.rs` only if `unload_name` is needed by the
  plugin catalog.

### 5.2 Tests

Add a `ReplacementCore` fixture providing `commands`, `events`, and `config`
and registering `replacement.ping`. Add a dependent plugin that requires
`commands` and registers `test.dependent`.

Tests:

1. `a_kernel_without_core_keeps_dependents_loaded_and_inactive`
2. `a_replacement_core_activates_dependents`
3. `core_can_be_unloaded_and_reinstalled`
4. `unloading_core_removes_services_and_commands`

Expected first RED output is a missing test/fixture symbol or an assertion
failure, not a compile error in unrelated code. Run:

```
cargo test -p lorebook-kernel --test kernel
```

Expected final: all kernel tests pass. Mutate `deactivate_tree` to skip
dependents and require the unload test to fail; restore it.

## 6. WASM allocator and guest SDK

### 6.1 Files

- `crates/lorebook-wasm/src/lib.rs`
- `crates/lorebook-wasm/tests/wasm.rs`
- `crates/lorebook-plugin-sdk/Cargo.toml`
- `crates/lorebook-plugin-sdk/src/lib.rs`
- `crates/lorebook-first-party-plugins/Cargo.toml`
- `crates/lorebook-first-party-plugins/src/lib.rs`
- `crates/lorebook-first-party-plugins/src/bin/*.rs`
- `plugins/manifests/*.toml`
- `plugins/bundled/*.{toml,wasm}`
- `tools/build-plugins.sh`

### 6.2 Host allocator contract

Add optional export support in `run()`:

```
lorebook_alloc(len: i32) -> i32
```

If present, call it for the command name and JSON arguments, then write into
the returned pointers. If absent, retain offset 1024. Never write at 1024 when
the export exists. Reject null/negative pointers and lengths above the host
limit.

Add a WAT fixture exporting `lorebook_alloc` and prove the host uses it. Keep
all existing WAT tests green to prove fallback compatibility.

### 6.3 SDK contract

The SDK exports:

- `Command { name, description }`;
- `GuestPlugin` with `id`, `commands`, and `run`;
- `Host` with `call`, `state_get`, and `state_set`;
- `export_plugin!(Type)` generating `lorebook_register`, `lorebook_run`, and
  `lorebook_alloc`;
- packed `[u32 LE length][UTF-8 JSON]` results;
- safe argument helpers and host-call buffer allocation.

The SDK must not grant capabilities. Manifests grant exact command patterns.
The first-party plugin crate must contain pure logic and host-trait tests; the
WASM binaries are thin `export_plugin!` wrappers.

### 6.4 Build contract

`tools/build-plugins.sh` builds all ten bins for
`wasm32-unknown-unknown --release`, copies each `.wasm` and manifest into
`plugins/bundled/`, and fails if a manifest id does not match its file. CI
rebuilds and runs `git diff --exit-code -- plugins/bundled` so committed
artifacts cannot drift.

## 7. Ten plugin contracts

Every plugin registers commands under its manifest id. All write-capable
commands default to preview and require an explicit `apply: true`.

| Plugin | Commands | Required host calls/state |
|---|---|---|
| `duplicate-audit` | `scan` | none |
| `count-pages` | `estimate` | `book.chapters`, optional `column.set` |
| `quality-check` | `book`, `books` | `library.get` for `book` |
| `extract-isbn` | `scan` | `book.chapters`, `library.get`, optional `book.update` |
| `reading-list` | `add`, `remove`, `list`, `move`, `clear` | `state.persist`, `library.get` |
| `clean-metadata` | `preview`, `apply` | `library.get`, optional `book.update` |
| `author-book-count` | `count`, `apply` | optional `column.set` |
| `manage-series` | `audit`, `apply` | optional `book.update` |
| `import-list` | `resolve` | `metadata.search` |
| `reading-goal` | `set`, `progress` | `state.persist` |

Each plugin gets at least one pure test and one WASM host integration test.
The host integration test loads the committed artifact, checks its manifest,
invokes every command with a valid fixture, and proves a denied call returns a
host error when its capability is removed.

## 8. Bundled installation and plugin lifecycle

### 8.1 Files

- `crates/lorebook-wasm/src/lib.rs`
- `crates/lorebook-wasm/tests/bundled.rs`
- `src-tauri/src/bundled_plugins.rs`
- `src-tauri/src/lib.rs`
- `ui/src/lib/api.ts`
- `ui/src/routes/+page.svelte`

### 8.2 Catalog commands

Add `plugins.install_bundled`, `plugins.uninstall`, and `plugins.reload`.
`CatalogPlugin` receives a `Kernel` clone and bundled artifact bytes. Install
writes atomically, refuses overwrite by default, loads the module, and returns
per-plugin status. Uninstall validates the id, unloads the plugin, removes the
manifest/module, and retains state unless `purge_state` is true. Reload
unloads and loads the same files.

Add `Kernel::unload_name(&str)` so a runtime plugin id does not require a
leaked static string. Existing `unload(&'static str)` remains.

### 8.3 App and UI

Embed the ten artifacts with `include_bytes!`/`include_str!` in
`src-tauri/src/bundled_plugins.rs`; do not add a second filesystem resource
mechanism. The app constructs `CatalogPlugin::with_bundled(...)`. The plugin
panel adds install, reload, and uninstall actions and displays the result.
The UI must not claim a plugin is active merely because its files exist.

## 9. Final gates and release

Run, in this order:

```
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
node --test tests/*.test.ts
cd ui && pnpm exec svelte-check --tsconfig ./tsconfig.json
cd ui && node node_modules/vite/bin/vite.js build
bash tools/build-plugins.sh
git diff --exit-code -- plugins/bundled
```

Then:

1. Commit code and docs with explicit paths.
2. Push `m3-2-dedupe`.
3. Create and push `v0.1.0` only after the validator and plugin gates are
   green.
4. Watch the tag workflow; do not publish manually if validation fails.
5. After the publish job, verify the latest release and manifest with `gh` and
   `curl`.
6. Update `docs/REMAINING.md`, `docs/ROADMAP.md`, `docs/DISTRIBUTION.md`, and
   the vault build log with the real run ids, hashes, and test counts.

The release is not complete if the tag workflow is green but the published
endpoint is absent, or if the app update round trip is claimed without an
observed install/restart.
