# Release, updater, core-plugin proof, and first-party plugin ecosystem

Date: 2026-12-05
Status: proposed and implementation-ready
Owner: Lorebook

## 1. Product outcome

Make the signed updater path usable and observable, close the remaining
architecture claims with executable evidence, and ship ten useful
Lorebook-native plugins selected from the jobs popular Calibre plugins perform.
The result must be installable and testable without Calibre binary-plugin
compatibility.

This is one release train with two surfaces:

1. **Release/update surface:** a validator gates publication of `v0.1.0`, the
   app can check/download/install/restart from its settings UI, and the
   reproducibility question is answered by measurement.
2. **Plugin surface:** the kernel proves that core is replaceable, the WASM
   host gains a safe guest allocator, and ten bundled plugins can be installed,
   listed, invoked, unloaded, and reinstalled.

## 2. Evidence and source boundary

The plugin selection uses the official Calibre plugin statistics page, fetched
on 2026-12-05 and vendored under `docs/wiki/calibre-plugin-stats/`:

- `stats.html`: <https://plugins.calibre-ebook.com/stats.html>
- `index.html`: <https://plugins.calibre-ebook.com/index.json> (the server
  returns HTML at this URL; the file is named `index.html` locally)
- SHA-256 values are recorded in that directory's README.

The counts are download totals, not active installs, retention, or user
satisfaction. They are a popularity proxy only. The source does not state a
licence; the files are retained as evidence and are not reused as code.

## 3. Goals

### 3.1 Release and updater

- Validate `latest.json` after all platform jobs finish and before publishing.
- Require entries for `linux-x86_64`, `darwin-aarch64`, and `windows-x86_64`.
- Require every referenced release asset to exist, be non-empty, and have a
  matching uploaded `.sig` asset.
- Require the manifest signature to equal the uploaded signature file content.
- Publish the draft only after validation succeeds.
- Add a settings action that checks, displays notes/version, downloads and
  installs, reports progress, and restarts the app.
- Keep update checks user-initiated; do not add a background update service in
  this release.

### 3.2 Reproducibility decision

Run two clean release builds with fixed `SOURCE_DATE_EPOCH`, path remapping,
and distinct target directories. Compare SHA-256 of the release binary.

The decision rule is fixed before the measurement:

- equal hashes: add a reproducibility CI gate for the binary and document the
  exact scope (binary only unless bundles are also equal);
- unequal hashes: record both hashes and the differing inputs, document
  “pinned inputs, not bit-reproducible”, remove the open gate from the
  checklist, and do not claim reproducibility.

No result may be inferred from a cached second build.

### 3.3 Core-plugin proof

- A kernel with no core plugin keeps dependents loaded but inactive.
- Loading a replacement core activates those dependents.
- Unloading core deactivates the dependency tree and removes its services.
- Reinstalling core reactivates the tree and restores command invocation.
- The proof uses the same `Plugin` trait as every other plugin; no code may
  special-case the string `lorebook.core`.

### 3.4 First-party plugins

Ship ten clean-room plugins which implement popular Calibre plugin jobs using
Lorebook's command surface. They are WASM modules with manifests and explicit
capabilities. They are not Calibre plugins and do not load Calibre Python.

| Lorebook plugin | Calibre popularity evidence | Job implemented |
|---|---:|---|
| `duplicate-audit` | Find Duplicates, 11,875 downloads | group exact title/author and ISBN duplicates |
| `count-pages` | Count Pages, 8,580 | count chapter words and estimate pages; optionally store a custom-column value |
| `quality-check` | Quality Check, 7,347 | report missing title, authors, cover, language, format, and ISBN |
| `extract-isbn` | Extract ISBN, 4,128 | extract and checksum ISBN-10/13 from chapter text; optionally merge an ISBN identifier |
| `reading-list` | Reading List, 4,101 | ordered, named, persistent book lists |
| `clean-metadata` | Clean Metadata, 3,573 | preview/apply whitespace and empty-value cleanup |
| `author-book-count` | Author Book Count, 3,361 | count books per author and optionally store a text column |
| `manage-series` | Manage Series, 3,052 | audit missing/duplicate series indices and optionally renumber |
| `import-list` | Import List, 2,705 | resolve a list of identifiers through the selected metadata provider |
| `reading-goal` | Reading Goal, 1,428 | persist a yearly target and calculate finished books from reading states |

The plugin count is a product choice, not a claim that these are the ten most
useful plugins for every library. The selection excludes higher-ranked plugins
whose job is already core or outside the product boundary.

## 4. Non-goals

- No Calibre Python/binary plugin compatibility.
- No device drivers, MTP, Kobo/Kindle device databases, DRM removal, ACSM,
  KFX, KePub, news, store, lending, or external account sync.
- No WASM filesystem or network capability. Plugins call explicitly granted
  Lorebook commands; `import-list` reaches providers only through
  `metadata.search`.
- No automatic installation of bundled plugins. The user chooses “install
  bundled plugins” in the plugin panel.
- No automatic background update checks.
- No claim that a Tauri updater signature is OS code signing.
- No Calibre desktop sync protocol. OPDS remains the network interoperability
  surface.

## 5. Architecture decisions

### 5.1 Release validator is a separate gate

The matrix jobs upload assets concurrently. A validator job runs after the
matrix, downloads `latest.json` and every `.sig` asset from the draft, and
validates the complete set. A publish job runs only after validation. This
avoids a race where one matrix job validates a manifest that does not yet
contain the other platforms.

Rejected alternative: validate inside each matrix job. It can pass while the
final manifest is incomplete because another job has not uploaded yet.

### 5.2 The app uses the official updater JS API

The Rust plugin remains the source of update metadata and verification. The UI
calls `@tauri-apps/plugin-updater` for `check()` and
`downloadAndInstall()`, then calls a small `restart_app` Tauri command. The
capability file grants `updater:default`; its old “talks to no network”
description must be corrected in the same commit.

Rejected alternative: a second custom HTTP updater. It would duplicate
signature verification and could drift from Tauri's installer semantics.

### 5.3 WASM guests receive an allocator export

The host currently writes command name and arguments at fixed guest offset
1024. That is safe for the handwritten WAT fixtures but can corrupt a Rust
guest's data segment. The host must prefer an optional
`lorebook_alloc(len) -> ptr` export and retain offset 1024 only as a fallback
for old modules.

The guest SDK implements `lorebook_alloc`, registration, packed JSON results,
host calls, state access, and logging. Every first-party plugin uses the SDK;
no plugin hand-writes the ABI.

### 5.4 Plugin lifecycle is explicit

`CatalogPlugin` gains bundled artifacts and a kernel handle. It registers:

- `plugins.list` (existing);
- `plugins.install_bundled` with `overwrite` defaulting to false;
- `plugins.uninstall` with `purge_state` defaulting to false;
- `plugins.reload`.

Uninstall unloads the plugin before removing its manifest/module. State is
retained unless `purge_state` is true. Reload unloads and loads the same files.
The UI exposes these actions only in the plugin panel.

### 5.5 Core replacement is tested at the kernel boundary

The replacement core in the test provides `commands`, `events`, and `config`
and registers a different ping command. The dependent plugin must activate
against it. This proves service composition, not just that a struct named
`CorePlugin` exists.

## 6. Data and compatibility

- Existing Calibre tables and applied migrations are untouched.
- Plugin state remains a sibling `*.state.json`; bundled installation writes
  only under the Lorebook plugin directory.
- `Kernel::unload_name(&str)` is additive; existing `unload(&'static str)`
  remains valid.
- `lorebook_alloc` is optional. Existing WAT modules continue to work.
- The app version remains `0.1.0`; the release tag is `v0.1.0`.
- The release endpoint remains the GitHub latest-release manifest.

## 7. Success criteria

Every criterion has a command or observable artifact:

1. `node --test tests/release-manifest.test.ts` passes and fails when a
   platform, asset, or signature is removed.
2. The tag workflow has a validator job after the matrix and a publish job
   after the validator; a failed validator leaves the draft unpublished.
3. `gh api repos/8ullyMaguire/lorebook/releases/latest` returns `v0.1.0` and
   the endpoint serves a manifest accepted by the validator.
4. `cargo test -p lorebook-kernel --test kernel` proves absent-core,
   replacement-core, unload, and reinstall behavior.
5. `cargo test -p lorebook-wasm --test bundled` loads all ten committed WASM
   artifacts and invokes every registered command.
6. `cargo test -p lorebook-first-party-plugins` proves each plugin's pure
   behavior and host-call contract.
7. The app's plugin panel can install bundled plugins, list them, invoke a
   command through `kernel_invoke`, uninstall, and reinstall.
8. The settings update action reaches `checking`, `available`, `downloading`,
   `installed`, `up-to-date`, and `error` states in a deterministic state test;
   the real update round trip is verified against the published release.
9. The reproducibility measurement produces two hashes and a documented
   verdict; no open checklist row remains for reproducibility.
10. `docs/REMAINING.md` records OPDS-only as a deliberate boundary and has no
    false “Calibre sync protocol” implementation row.

## 8. Risks

- A release validator can reject a valid manifest if Tauri's platform key or
  asset naming changes. The validator must report the exact missing key and
  asset rather than silently accepting a partial release.
- A first release can expose updater installer problems that local AppImage
  signing cannot prove. The release is published only after the manifest gate;
  the app round trip remains a separate verification step.
- A plugin can call a write command. Manifest grants are exact command
  patterns, and the plugin panel displays them; no wildcard write grant ships.
- Bundled WASM artifacts can drift from source. The build script and CI check
  must rebuild and compare them.
- A reproducibility result can be accidentally produced by a cached build.
  The script must use distinct target directories and fail if either build was
  reused.
