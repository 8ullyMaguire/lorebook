# Lorebook — Roadmap

**Status:** direction, 2026-12-05. R0 is built except the live webview gate; the
plugin kernel and the `lorebook.library` / `lorebook.scan` plugins are loaded by
the Tauri shell. R1 is active: read-only libraries, busy-timeout handling,
embedded metadata/cover extraction, the book editor, bulk edit, trash, merge, custom columns and the metadata
provider registry are done; recent libraries, a real Calibre v27→v28 migration gate and the 10k
performance baseline exist, and CI covers the three desktop platforms. All six
metadata providers are enabled. This
file owns product direction and stage order. `SPECIFICATION.md` owns the data
model and the Calibre compatibility contract; `PLAN.md` owns the per-milestone
implementation detail. Where this roadmap and the spec disagree, this file
records the newer direction and the spec is corrected in the same commit.

## 1. Thesis

**Calibre-compatible core, vim-like surface.**

Lorebook is not trying to be a slightly different Calibre. It is trying to be
the library manager Calibre cannot be: the same `metadata.db`, the same
Calibre-readable result, but a small, composable, configurable surface that a
user can reshape without forking the application.

The vim analogy is about **configurability and composition, not modal editing**.
A vim keymap can be a shipped preset; the default can be a conventional desktop
keymap. What matters is that every action, view and computed value is
addressable and replaceable:

- every user action is a **command**;
- every list is a **query plus a layout**;
- every computed value is a **template**;
- every automation is a **chain of commands**;
- every extension is a **plugin with capabilities**;
- every subsystem is a **plugin**, including the core;
- every default is a **preset**, not a branch in the code.

The plugin model is the Cordis model: registrations are **revertible effects**,
dependencies are declared **coeffects**, and unloading a provider deactivates
its dependents first. The core is a plugin (`lorebook.core`), not a privileged
layer. `docs/PLUGIN-KERNEL.md` owns the design; the kernel is the first R0
deliverable, not an R5 afterthought.

The two non-negotiables:

1. **Calibre is the storage contract.** A library Lorebook edits must remain
   readable by Calibre. This is what makes it a replacement rather than a
   migration.
2. **The user owns the surface.** Columns, views, keymaps, actions and
   extensions are data, not hardcoded UI.

## 2. What "general" means

A general replacement must work for a reader with 200 EPUBs, a researcher with
10,000 PDFs, a comics reader with CBZ files, and a fanfiction reader with a
custom column set. That means:

- **Neutral defaults.** No fandom, ship, chapter or AO3 vocabulary in the core.
  The fanfiction setup is a preset.
- **Formats with a capability matrix.** EPUB, MOBI, AZW3, PDF, TXT, CBZ/CBR and
  DJVU are common; each has a defined state for metadata extraction, cover
  extraction, reading and writing. A format is not "supported" if the app can
  only see its filename.
- **Metadata from the file, then from providers.** Embedded metadata is the
  first source; a provider registry fills gaps; the user accepts per field.
- **Library management, not just listing.** Edit, bulk edit, merge, delete to
  trash, restore, multi-library, read-only libraries on a NAS.
- **Interop beyond the desktop.** Read-only OPDS makes the library usable from
  phones and e-readers. Calibre has no documented two-way desktop sync protocol,
  so Lorebook does not claim one. A server is optional, not required.
- **Accessibility and translation.** Keyboard-first, screen-reader labels,
  scalable UI, translatable strings. A configurable app cannot be
  English-only and mouse-only.
- **Distribution.** Signed installers for macOS, Windows and Linux, an update
  path, and a reproducible build.

## 3. What "configurable" means

The surface has five layers. Each is data, and each is testable without a UI.

| Layer | What the user can change | Stored as |
|---|---|---|
| Command | The action itself, its arguments, its undo behaviour, its keybinding, its palette entry | command registry + keymap |
| View | Query, columns, sort, grouping, pane layout, density, row template | view definition |
| Column | Datatype, label, display template, colour rules, visibility | custom-column definition |
| Automation | Ordered command steps, conditions, trigger (selection, event, schedule), run log | action chain |
| Extension | New commands, metadata providers, format readers/writers, views, event subscribers | signed plugin + capability manifest |

The core ships the registry and the built-in commands. It does not ship a fixed
menu tree that users cannot change. A menu is one rendering of the command
registry, not the source of truth.

**The core is a plugin.** The kernel has no library, no Calibre and no UI
knowledge. `lorebook.core` provides `commands`, `events` and `config` through
the same `Plugin` trait a future WASM plugin will implement. The application
loads it at startup, and a replacement core that provides the same three
services is a legal configuration. This is what makes the rest of the layers
composable rather than aspirational: if the core cannot be unloaded, nothing
above it can be trusted to unload either.

**Configuration is a file.** A profile is a TOML document, versioned and
exportable. Settings live in the profile, not in hidden per-widget state. A user
can keep a `desktop.toml`, a `vim.toml`, a `fanfic.toml`, and switch between
them. Library-specific settings are separate from global settings.

**The CLI is the same surface.** `lorebook query`, `lorebook scan`,
`lorebook import`, `lorebook export` call the same commands as the UI and emit
JSON. If a feature cannot be driven from the CLI, it is not a command yet.

### Parity is the floor, not the differentiator

Calibre already has columns, templates, search, a tag browser, virtual
libraries, column colouring, plugins, a content server and a viewer. Lorebook
must match those before it can claim to be a replacement. The difference is not
a longer feature list; it is that each of those is **composable**:

| Calibre | Lorebook target |
|---|---|
| A fixed column set with a column editor | Columns are data; display templates and colour rules are part of the column definition |
| A template language used by composite columns | The same language is available to views, save-to-disk, metadata mapping and chains |
| Saved searches / virtual libraries | Views are query + layout + columns, exportable and shareable |
| In-process Python plugins | Out-of-process WASM plugins with declared capabilities, commands and events |
| A fixed menu and toolbar | A command registry with a palette, keymaps and a TOML profile |
| A desktop GUI | The same commands over a CLI/JSON surface and an optional read-only server |

If a feature cannot be expressed as a command, a view, a column, a template, a
chain or a plugin, it is probably a hardcoded screen — and hardcoded screens are
what this direction is trying to avoid.

## 4. What changes from the current spec

The current specification was written for a fanfiction-first, reference-first
desktop app. The general/configurable direction keeps the Calibre core and the
custody model, but changes five product choices. These are the decisions this
roadmap makes; the spec carries a direction note pointing here.

| Area | Current spec | General direction | Why |
|---|---|---|---|
| Scan default | Scanned folders produce `reference` sources, the "no second copy" default | `managed` is the default for import; `symlink` is the opt-in no-copy mode; `reference` is an explicit Lorebook-only library with a Calibre-visibility warning | Calibre cannot see a file outside its library folder. A replacement whose default result Calibre cannot read is not a replacement. Reference-only remains a mode for users who want it. |
| Default columns | The fanfiction column set in §5.1 | Neutral core: rating, tags, series, publisher, languages, identifiers, reading status. The fanfiction set is a preset | General users should not open the app to `#fandom`, `#relationships` and `#fff_*`. |
| Analytics / exchange | Opt-out analytics and metadata exchange are core milestones (M9, M12) | Optional, deferred, and never required for a core feature. No telemetry by default | A local-first, configurable tool earns trust by having no phone-home. Exchange can be a plugin/instance feature later. |
| Server | Explicitly "no server"; content server late and read-only | No server required for desktop; an optional read-only server and OPDS surface are first-class (R4) | Readers, phones and multi-device access are general needs, and Citadel proves the shared-core/server shape works. |
| Write model | A single-writer journal applied through `calibredb`, refusing a library Calibre holds | Direct writes with lock detection, transactions and `metadata_dirtied` for desktop; a single-writer service if a multi-user server is added | Direct writes keep edits instant and the server possible. The journal is a safety mechanism, not a product requirement; the server case needs a real decision, not an inherited one. |

Two things do **not** change:

- **Calibre compatibility.** Direct writes still register Calibre's SQL
  functions, preserve its triggers, and mark `metadata_dirtied`.
- **The custody model.** Content hash is identity, absence is `missing` never a
  deletion, and an uncertain pair goes to the inbox.

**The fanfiction setup becomes the first preset.** The §5.1 columns, chapter
progress, AO3/FFN metadata backfill and the mark-as-read chain still ship, but as
a `fanfic` profile selected at setup or installed from a preset file
(`presets/fanfic.toml` once R3 lands). It is also the regression test for the
preset system: if the fanfic profile cannot be expressed without core branches,
the preset model is not general enough.

## 5. Stages

Stages are outcomes, not a waterfall. The command registry (R3) is started in
R1 because every R1 action should be a command from its first commit. R0 is the
only active stage; the others are sequenced but not promised.

### R0 — Kernel and custody wire (DONE 2026-12-05, except the webview gate)

**Outcome:** a real folder becomes curated books, with an inbox for uncertainty,
and Calibre can open the result — all actions registered through the plugin
kernel.

**R0.0 — Plugin kernel. DONE 2026-12-05.** `crates/lorebook-kernel` provides
`Plugin`, `Context`, `Kernel`, `CommandRegistry`, `EventBus` and `ConfigStore`;
`CorePlugin` is loaded through the same API as any other plugin and provides
`commands`, `events` and `config`. Effects revert LIFO, dependents deactivate
before their provider, cycles and duplicate services are refused, and a failed
`apply` leaves nothing behind. The Tauri shell loads the core plugin and exposes
`kernel_commands` and `kernel_invoke`. **Proof:** `cargo test -p
lorebook-kernel --test kernel` (9 passing); `kernel_commands` includes
`core.ping` and `core.commands`. Full design: `docs/PLUGIN-KERNEL.md`.

**R0.1 — Custody wire. DONE 2026-12-05.** The plugin migration and the wire
landed together:

- `lorebook.library` owns the open library behind `LibraryService` and
  registers `library.create/open/close/path/list/get`.
- `lorebook.scan` depends on `lorebook.library` and registers
  `scan.run/inbox/resolve/missing/locate/adopt/import/import_book`. One writer,
  no second connection.
- `record_file` calls `lorebook_parse::parse` and attaches title, author,
  series, series index and tags; `propose_dedup_pairs` calls `dedupe_decision`
  and `propose_pair`, and a known pair is not re-proposed.
- `import_source` defaults to a managed copy in the Calibre layout
  (`{author}/{title} ({book})/{title} - {author}.{ext}`), with `books.path` and
  `data.name` updated and a temporary-file + rename write. Symlink is the
  no-copy option; `reference` is the explicit Lorebook-only mode.
- `scan.locate` re-points a missing source; format must match and, unless
  `force`, the bytes must match the recorded hash. The UI asks before forcing.
- The UI has scan, Inbox (merge/keep/defer with evidence), missing files with a
  "locate file" action, and an explicit import action.
- The scan itself still never writes `managed`; missing never deletes; merge is
  a transaction.

**Proof:** `cargo test -p lorebook-scan --test scan` — 28 passing, including a
100-unique-file scan (100 books, 100 sources, 0 duplicate hashes), one
proposal per pair, no re-proposal on rescan, an answered pair staying answered,
managed/symlink/reference imports, three locate cases, and Calibre 9.19's own
`calibredb list` reading a managed import. `cargo test -p lorebook-scan-plugin`
— 7 passing. Mutation check: removing the `pair_is_known` guard makes the
re-proposal test fail `left: 1, right: 0`, then restored. Full suite: 151
passing; clippy clean; UI check and build clean.

**Resolved in R0:** the live webview check now passes under Xvfb (`:99`,
Vite on `127.0.0.1:1420`), which exposed and fixed the literal `\uXXXX` labels.
The only remaining display caveat is Hyprland-specific WebKitGTK paint, an
environment issue rather than a custody-wire defect.

The locate-file action and the real-`calibredb` gate closed on 2026-12-05.

### R1 — General library foundation (DONE 2026-12-05; external distribution items below)

**Outcome:** a general user can import, edit, organize and package a library
without opening Calibre.

**R1.1 — Read-only libraries and lock behaviour. DONE 2026-12-05.**
`open_library_read_only` opens with SQLite's own `SQLITE_OPEN_READ_ONLY` flag,
sets `query_only=ON`, a 5s `busy_timeout`, and registers Calibre's SQL
functions so the `meta` view still reads. It never applies the additive schema.
`lorebook.library` exposes `library.open` with `read_only` and
`library.read_only`; `lorebook.scan` refuses every write command with a
product message while `scan.inbox` and `scan.missing` keep working. The UI has a
read-only checkbox, a badge, and hides scan/import/locate. **Proof:**
`cargo test -p lorebook-calibre --test interop` (29 passing, including a
read-only write refusal and the busy timeout); `cargo test -p
lorebook-library-plugin` (5) and `cargo test -p lorebook-scan-plugin` (8)
cover the command surface.

**R1.2 — Embedded metadata and covers. DONE 2026-12-05.** New crate
`lorebook-extract`: EPUB OPF metadata and cover (Calibre `calibre:series` and
EPUB3 `belongs-to-collection`), MOBI/AZW3 EXTH metadata and cover, PDF Info
metadata plus a `pdftoppm` first-page cover, CBZ `ComicInfo.xml` plus first-image
cover, and TXT filename-only. Format sniffing is by magic bytes with the
extension as a tie-breaker; the capability matrix says CBR/DJVU are scan-only.
Scan precedence is embedded field → filename parser → stem, with no invented
author. A managed import writes the cover next to the book and sets
`books.has_cover`; a missing cover or missing poppler is a warning, never a
failed import. **Proof:** `cargo test -p lorebook-extract` (9 passing, real
ZIP/MOBI fixtures); `cargo test -p lorebook-scan --test scan` (32 passing,
including embedded-beats-filename, filename fallback, and cover-on-import).
Mutation check: forcing the filename author over the embedded one fails
`left: "Wrong Author", right: "Embedded Author"`. Full suite: 168 passing.

**R1.3 — Book metadata editor. DONE 2026-12-05.** `book.update` edits title,
authors, series/index, tags, publisher, languages, identifiers and comments in
one `BEGIN IMMEDIATE` transaction with `metadata_dirtied`; a stale
`expectedModified` token is refused and changes nothing. `book.set_cover` copies
an image next to the book under its magic-byte extension and sets
`books.has_cover`. The detail pane has the edit form and a cover picker; both
are hidden on a read-only library. **Proof:**
`cargo test -p lorebook-library-plugin` (9 passing, including the stale-write
refusal and cover copy). Mutation: disabling the conflict check fails the stale
test, then restored. Full suite: 172 passing.

**R1.4 — Bulk edit, trash and merge. DONE 2026-12-05.** `book.bulk_update` edits
tags/publisher/series/languages for many books in one `BEGIN IMMEDIATE`
transaction; unknown ids refuse the batch. `book.trash`/`book.restore` move
directories through `.lorebook-trash` and an additive `book_trash` payload, so
the files and metadata come back; `library.trash` lists them. UI: multi-select,
bulk-edit form, confirmed trash, trash view. Merge adds `book.merge_preview`
(field conflicts and format overlap) and `book.merge` (files and metadata move
into the keeper, overlap refused). **Proof:** library plugin 14 tests; full
suite 177. Mutations: skipping the directory move fails the restore test;
disabling the overlap check fails the merge preview test; both restored.

**R1.5 — Custom columns. DONE 2026-12-05.** All non-composite datatypes create
Calibre's own value/link tables and triggers; series carries the index, rating
is 0-10, multiple text is supported, enumeration keeps its allowed values.
Composite is refused until R2. Delete marks `mark_for_delete`. UI: columns
manager plus typed per-book value editing. **Proof:** library plugin 15 tests;
full suite 178; `calibredb show_metadata` reads `Arc: Saga [2]`, `Mood: calm`,
`Score: 4`. Mutation: allowing composite fails the refusal test, then restored.

**R1.6 — Metadata providers. DONE 2026-12-05.** Providers are JSON data
(`ProviderSpec`: capability flags, endpoint, format, method/body/headers, cover
template, field paths, interval), parsed by `lorebook-metadata`. A generic JSON
adapter drives Open Library, Google Books (key) and LOC; a GraphQL POST
transport drives Hardcover (key); a Dublin Core XML adapter drives DNB and
K10plus SRU. All six are enabled. `metadata.providers` and `metadata.search`
are commands; search has a per-provider interval and a five-minute cache; the
UI pre-fills the edit form from a suggestion and can apply fields one at a time.
**Proof:** metadata 12 tests; live "dune" searches against Open Library, DNB and
K10plus; full suite 270. Mutation: forcing GET on the GraphQL provider fails its
transport test, and routing XML through JSON fails the Dublin Core test, both
restored.

**R1.7 — Library modes and schema harness. DONE 2026-12-05.** Recent
libraries persist in `recent.json` (deduplicated, 20 entries, override for
tests); several libraries stay open with one active path (`library.switch`,
`library.open_list`). The schema harness is real: our code creates v27,
Calibre 9.19 upgrades it to v28, then our reads and writes still work and
Calibre reads the new book back. Windows drive, mixed and UNC paths parse to
the filename. **Proof:** interop script `15 passed, 0 failed`; parse 11 tests;
workspace 256. **Version floor:** v27 is the oldest accepted; v25/v26 are
refused with advice, so the fixture work is no longer required.

**R1.8 — 10k performance baseline. DONE 2026-12-04.** A committed ignored test
builds 10,000 books and records insert throughput, cold open, warm page and deep
offset page; `docs/perf-baseline.md` holds the numbers and hardware. Measured:
2,380 ms insert (0.238 ms/book), 2 ms cold open, 1 ms warm page, 74 ms deep
page. Gates (1 s warm, 5 s cold) were fixed before the run; forcing the warm
gate to 0 fails the test, then restored.

**R1.9 — Distribution. DONE 2026-12-05.** CI (fmt, clippy, tests, UI
check/build) on Linux, macOS and Windows, plus tag-only bundle jobs for x86_64
Linux, aarch64 macOS and x86_64 Windows. The Tauri updater keypair was
generated, its public key and endpoint are committed, the GitHub signing
secrets are set, and the release job uses `tauri-action@v1` to sign, upload and
draft a release. Workflow run `47526621875` passed all gates and published
`v0.1.0` with 14 assets; the published `latest.json` validates as
`latest.json ok: 3 platforms, 14 assets`. The release binary is
bit-reproducible. **Still external:** OS notarisation/Authenticode, Linux
aarch64, and a live install round trip from an older installed build.

**R1.10 — Packaging proof. DONE 2026-12-04.** A 100-file mixed fixture (34
EPUB with metadata and covers, 33 PDF, 33 CBZ) scans and imports end to end:
100 books, 67 covers, 34 embedded titles, 34 author links, no errors, 5.5 s.
Mutating the cover write drops covers 67 → 0 and the test fails. The fixture
also caught that EPUB cover metadata names a manifest id, not a filename.

**Remaining R1:**

- **Custom columns (R2 part).** Composite columns, built-in display templates
  and the column editor are done; see R2.5 in `docs/PLAN.md`.
- **Metadata providers.** A registry with capability flags (`requiresKey`,
  covers, subjects, language, free-text), rate limits, caching and per-field
  suggestions. Start with Open Library, Google Books (key), Hardcover, DNB,
  K10plus and LOC; the registry is the API, not a hardcoded menu.
- **Library modes.** Recent libraries, several open libraries and the Calibre
  v27→v28 harness are done (R1.7); Windows/UNC path tests pass. The v27
  version floor replaces the v25/v26 fixture work.
- **Performance baseline.** Done (R1.8): `docs/perf-baseline.md`, executable
  ignored test, gate fixed before the run.
- **Distribution.** macOS/Windows/Linux x64 (and Linux aarch64) CI, signed
  builds, an update path, and a reproducible-build check.
- **Commands, not new IPC.** New actions register into the kernel. A Tauri
  command may be a thin adapter for an existing frontend call, but the action
  itself has a stable command id and is invokable from the CLI and the palette.

**Proof:** 100 mixed EPUB/PDF/CBZ files import with metadata and covers; a
10k-book library opens and pages within the recorded baseline; Calibre opens
every library the editor wrote; a read-only library rejects writes with a
useful error (achieved R1.1); installers exist for the three platforms.

### R2 — Calibre parity and discovery

**Outcome:** search, columns, tags and views are at least as good as Calibre's,
and the data is compatible.

- Port Calibre's search parser and compile it to SQL. Bare terms, `field:value`,
  comparisons (`#word_count:>10000`), dates, `and`/`or`/`not`, parentheses,
  custom columns and saved searches.
- FTS5 over title, authors, series, tags, comments, descriptions and indexed
  book text; extract text from EPUB chapters and PDF text layers, incrementally,
  off the UI thread, with per-book status and snippets.
- Port the template language with a fixed function registry, visible errors,
  the `#length`/`#read_dates` programs, and a composite cache with dependency
  tracking.
- Tag browser with hierarchy (`>` nesting), counts and sort modes; column
  colouring; virtual libraries as saved queries with counts. (`count`/`tag`
  combine modes are not a Calibre feature; the phrase is dropped.)
- The full column editor (done in R2.5): create/edit/delete custom columns,
  reorder, hide, display templates, per-column formatting.

**Proof:** template results match Calibre's Python on the recorded cases;
search grammar cases match the spec; a 10k-book FTS query returns snippets
within the baseline; a composite column recalculates when a dependency changes;
Calibre still opens the library.

**R3.1 — Command metadata and permissions. DONE 2026-12-05.** `CommandSpec`
carries undo + permission builders; `invoke_as` enforces declared grants while
the trusted desktop `invoke` passes `None`; `book.update`, `book.set_cover`
and `book.bulk_update` are undoable + `library.write`. 1 test; mutation
disables the grant check. A server that supplies grants is still open.

**R3.2 — Palette and keymap dispatch. PARTIAL 2026-12-05.** Ctrl/Cmd+K palette
fed by `core.commands`, dynamic argument fields, `kernel_invoke`; profile
single-key and one-second chord bindings use the same registry. svelte-check
0/0 and build ok; the Tauri window remains unverifiable on this host. Conflict
detection remains open.

**R3.3 — Profiles. PARTIAL 2026-12-05.** New `lorebook-profile` crate layers
global and library TOML, merges keys and views, preserves plugin sections;
`profile.load`/`profile.export` commands and UI chips. 5 profile tests + 1
kernel test; mutation breaks view merge. Keymap execution, pane layouts and a
profile editor remain open.

**R3.5 — Command history. PARTIAL 2026-12-05.** Registry ring + JSONL file
via `LOREBOOK_COMMAND_HISTORY`, `core.history`, palette "recent" list; entries
store their arguments and `core.replay {name?}` re-runs the last successful
command. 2 tests; mutations remove the record call and null the stored args. A
chain editor remains.

**R3.4 — CLI, first slice. DONE 2026-12-05.** `crates/lorebook-cli` ships
`lorebook query|scan|import|export`, all calling shared crate functions. A bad
query exits non-zero. 2 CLI tests; mutation disables numeric validation. 215
workspace tests.

## R3 — The configurable surface

**Outcome:** a user can reshape the app without writing code.

- **Command registry.** Stable ids, typed arguments, undo metadata, permission
  metadata. The UI, keymap, palette, CLI and plugins all call the same registry.
- **Command palette and keymaps.** Default desktop keymap plus a `vim` preset;
  user keymap overrides; conflict detection.
- **Profile config.** TOML profiles for global and per-library settings;
  versioned schema; import/export; reset to defaults; a documented precedence
  order.
- **Views and layouts.** Saved queries, visible columns, sort, grouping, pane
  layout, density, row template; a layout editor, not a fixed three-pane UI.
- **Themes.** Design tokens as data; light/dark/high-contrast; user token
  overrides; no hardcoded colours in components.
- **Headless CLI.** `lorebook query --json`, `scan`, `import`, `export`,
  `resolve`; same commands, same validation, scriptable.

**Proof:** a profile that adds a column, a view, a keybinding and a chain is
applied without recompiling; the command palette executes every registered
command; a CLI query returns the same rows as the UI; config round-trips
byte-for-byte.

#**R4.1 — Read-only OPDS. PARTIAL 2026-12-05.** New `lorebook-opds` crate:
navigation + paged acquisition feeds, search, downloads, per-device Basic/query
keys, path containment. CLI `serve`. 3 OPDS tests + 1 binary smoke test;
mutation bypasses auth and the 401 fails. By-author navigation and thumbnails
remain open. Calibre sync is a deliberate non-goal: no documented two-way
desktop protocol exists.

## R4 — Interop: server, OPDS and readers

**Outcome:** the library is usable from a phone, an e-reader and another
computer, without making the desktop app depend on a server.

- Optional `lorebook-server` binary sharing the core; read-only in v1; token
  auth; localhost by default, LAN binding behind an explicit confirmation.
- OPDS 1.x navigation, acquisition and search; per-device keys; cover and
  format links.
- No Calibre sync protocol: Calibre exposes OPDS/content-server surfaces, not a
  documented two-way desktop sync protocol. OPDS is the interop boundary.
- A read-only web client for browse/search/download; no editing.
- Users, roles and view-only grants only if multi-user is enabled; a single
  user can run without accounts.

**Proof:** an OPDS client lists and downloads a book; a view-only user gets 403
on writes; a read-only server cannot mutate `metadata.db`.

#**R5.5 — Metadata backfill. DONE 2026-12-05.** `metadata.backfill` fills only
blank authors/tags/languages/ISBN from a provider's first suggestion, with
`expectedModified`; `LibraryPlugin::with_providers_json` enables a fixture
registry. 1 test against a local HTTP server; mutation drops `authors` from the
report.

**R5.4b — WASM event bus. DONE 2026-12-05.** `events.emit` is grantable;
events are validated, queued per invocation, and published on the kernel bus
after the command returns. 1 test covers grant and denial; mutation removes
the runtime check.

**R5.4 — WASM host. DONE 2026-12-05; trust policy open.** New `lorebook-wasm`:
manifest capabilities, namespace enforcement, fuel metering, JSON ABI, startup
scan of the plugin directory. 17 tests including ten embedded artifacts;
mutations disable the capability gate and the state reload. `state.persist`
keeps a bounded key/value map in a sibling `*.state.json`; scoped
`commands.call:<pattern>` invocation; `plugins.list`, `plugins.install_bundled`,
`plugins.reload` and `plugins.uninstall` back the settings panel. A file/network
capability set and signing/untrusted-plugin policy remain open.

**R5.3 — Chains and macros. PARTIAL 2026-12-05.** `chain.run` plus persisted
`chain.save/list/delete/run_saved` over additive `command_chains`; failures name
the step and nested chains are refused. The UI has a chain editor over the same
commands. 1 Rust test; mutation ignores the failure. Parameters and grouped
undo remain open.

**R5.3 — EPUB merge/split. DONE 2026-12-05.** `builtin.epub_split` and
`builtin.epub_merge` reuse the spine reader and write fresh OPF/manifest/spine
containers. 1 test covers 3-way split and 6-chapter merge; mutation writes all
chapters into every split file.

**R5.2 — General undo/redo. PARTIAL 2026-12-05.** SQLite sessions record a
changeset for every `with_library` write; `history.undo|redo|status` invert and
apply it, stacks clear on open. 1 test; mutation skips inversion. Persistence,
labels, chains/macros remain open.

**R5.1 — Built-ins plugin. DONE 2026-12-05; plugin-level undo open.** New
`lorebook-builtins`: page counts (EPUB/CBZ/PDF) into a custom column and
filename parsing against a pattern. `page_count` in extract. 2 builtins tests
and 1 extract test; mutation zeroes the spine count. Metadata Backfill is R5.5
and EPUB merge/split is R5.3; plugin-level undo for these writes remains open.

## R5 — Automation and plugins

**Outcome:** users automate their own workflow and extend the app without
waiting for a release.

- WASM plugin host in a separate process, JSON-RPC over stdio, implementing the
  same `Plugin` contract the built-in kernel already uses; deny-by-default
  capabilities (`library.read`, `library.write`, `files.read`, `files.write`,
  `net.fetch`, `storage.app`, `events.subscribe`).
- Event bus: `book_added`, `metadata_changed`, `scan_completed`,
  `metadata_fetched`, `format_converted`.
- Action chains over selections, events and schedules; conditions; run log;
  per-step results.
- Undo/redo for metadata and library operations, plus a command history that
  can be inspected and replayed.
- Built-in plugins as packages: Filename Parser, Count Pages, Metadata
  Backfill, Action Chains, EpubMerge/Split. They exercise the same API a third
  party uses.

**Proof:** a plugin adds a command and a provider and is denied `net.fetch`
without consent; a chain runs on a selection and on an event; undo restores the
pre-change metadata; the run log explains a half-failed chain.

#**R6.3 — Metadata exchange. DONE 2026-12-05 (file transport).** `lorebook export`
plus `lorebook apply-metadata FILE`, with `expectedModified` guarding concurrent
edits. 1 CLI test; mutation applies no items. Network exchange remains out of
scope; files are the transport.

**R6.2 — Conversion export. DONE 2026-12-05 (export only).** `builtin.convert`
wraps `ebook-convert` with a closed format allowlist and explicit output path;
no format is added to the book. 1 test (EPUB→TXT); mutation zeroes the byte
count. In-library conversion (adding the result as a format) remains open.

**R6.1 — Reader and progress. DONE 2026-12-05.** `reading_state` read/write
functions + commands; `epub_chapters` + `book.chapters`; sandboxed reader modal
with per-device fraction, chapter-start and text-node CFI, inlined images, list
progress and AZW3/MOBI conversion. 3 Node CFI tests; mutation removes the
odd-step guard.

## R6 — Reading and ecosystem

**Outcome:** reading and sharing are possible without leaving the ecosystem,
and the optional network features are opt-in.

- EPUB reader in the web client first, then desktop; PDF via the browser
  viewer; CBZ as an image sequence. AZW3/MOBI read through Calibre's converter
  into a temporary EPUB (2026-12-05).
- Position (CFI + fraction), chapter (user-owned column), status; continue
  reading; derived "behind/stalled/finished" views.
- Optional metadata exchange with configured instances, opt-in, per-field
  suggestions, provenance.
- Optional format conversion and send-to-device; OPDS is the default way to
  move a book.
- i18n and accessibility pass across the surface.

**Proof:** a reader writes a CFI that survives a reflow; an exchange suggestion
is accepted per field with provenance; the app is usable with a keyboard and a
screen reader. Network reading position is not claimed: Calibre has no
documented two-way desktop sync protocol, and OPDS is read-only.

## 6. Citadel: what to adopt, adapt, reject

Citadel is the mature reference for the Calibre-compatible core and the
server/OPDS surface. It is not the reference for configurability: it has no
user plugin host, no action chains, no template language, no composite columns
and no full-text search.

| Citadel capability | Verdict | Where | Why |
|---|---|---|---|
| Direct Calibre writes, Calibre SQL functions, `metadata_dirtied` | **Adopt** | already | The compatibility core; Lorebook already does this. |
| `metadata_dirtied` instead of writing `metadata.opf` | **Adopt** | already | Let Calibre write its own backup; Citadel's #251/#256 is the precedent. |
| `open_read_only`, WAL, `busy_timeout`, connection pool | **Adopt** | R1 | A NAS/read-only library is a general need; concurrent readers must not corrupt. |
| Schema versions v25-v28 and migrations | **Adopt** | R1 | Calibre moves; a replacement must open current libraries and refuse old ones with advice. |
| Upload staging, review sheet, duplicate prompt | **Adopt** | R0/R1 | The inbox is the back end; Citadel's review UX is the front end. |
| Embedded metadata and cover extraction | **Adopt** | R1 | EPUB/MOBI/PDF cover and metadata are table stakes; PDF covers via `pdftoppm`. |
| Book editor, multi-select, delete to trash, bulk edit | **Adopt** | R1 | General library management. Citadel's #172 is shipped; #302 adds bulk series/tags/languages/publisher. |
| Custom columns (partial: no series/rating/composite) | **Extend** | R1/R2 | Citadel proves the read/write shape; Lorebook must add the missing types and a column editor. |
| Smart shelves / saved filters | **Adopt** | R2 | The general form of virtual libraries. |
| Metadata provider registry with capability flags | **Adopt** | R1 | A provider is data, not a menu branch; keys, covers, subjects, language, free text. |
| OPDS 1.x, per-device keys | **Adopt** | R4 | The cheapest way to make phones and e-readers useful. |
| Headless server, web client, users/roles/view-only grants | **Adapt** | R4 | Read-only v1; multi-user writes later; the desktop must not require a server. |
| Benchmark example (`bench_library_queries`) | **Adopt** | R1 | Turn it into a committed baseline and a gate; performance is a feature. |
| Four-platform CI, auto-update, reproducible-build issue | **Adopt** | R1 | A general app needs installers and trust; Linux aarch64 is a known gap. |
| Send-to-device (#203) | **Defer** | R6 | OPDS covers most of the demand; a device DB is a separate product. |
| Device drivers (Kobo/MTP/Kindle), store, news, lending | **Reject** | — | Hardware, commerce and content surfaces; not library management. |
| Calibre plugin compatibility | **Reject** | — | Calibre plugins are in-process Python; the capability host is the replacement. |
| Full browser client as a v1 requirement | **Reject** | — | R4 ships read-only browse/download; editing stays desktop until the surface is stable. |
| Analytics and metadata exchange as core | **Reject as core** | R6/optional | A local-first configurable tool ships no telemetry by default; exchange is opt-in. |

**What Citadel does not have, and the vim direction requires:** a command
registry with keymaps and a palette, profile config, user-defined views and
layouts, a CLI/JSON surface, undo/redo, a user plugin host, action chains, a
template language, composite columns, full-text search and an in-app reader.
Citadel is a source for the Calibre core and the server/OPDS surface, not for
the configurable surface. Those are R2, R3, R5 and R6 above.

## 7. Decisions

Decided 2026-12-05 unless the row says otherwise. A decision is recorded here
with the alternative that lost, so a later reader does not re-litigate it by
accident. Reversing one requires a dated amendment, not a quiet edit.

| # | Decision | Choice | Why | Revisit |
|---|---|---|---|---|
| D1 | Import default | **Managed by default** for a Calibre-compatible library. `reference` is a first-class per-library and per-profile mode and can be set as the user's default; `symlink` is the opt-in no-copy mode. | Calibre cannot see a file outside its library folder, and the product promise is that Calibre can open what Lorebook writes. Reference-first is a supported configuration, not the out-of-box default. A first-run choice recommends managed and lets a user pick reference with the warning attached. | R1 |
| D2 | Direct writes vs single-writer journal | **Direct writes** with lock detection, transactions and `metadata_dirtied` on desktop; a single-writer process only if a multi-user server is added. | The desktop does not have the concurrency problem the journal solves. Making every edit asynchronous is a tax paid by every user for a server that may never exist. | R4 |
| D3 | Fanfiction columns | **Neutral core defaults**; the §5.1 set becomes the `fanfic` preset. | General users should not open the app to `#fandom`, `#relationships` and `#fff_*`. The preset is the regression test for the preset system. | R1 |
| D4 | Analytics | **Drop from the core roadmap.** If it returns, it is an opt-in aggregate with a real endpoint, never a tier users must reason about. | A local-first, configurable tool earns trust by having no phone-home. | never |
| D5 | Metadata exchange | **Optional plugin/instance feature in R6**, off by default, per-field provenance. | Exchange is a network feature with a trust boundary; it is not required to manage a library. | R6 |
| D6 | Server scope | **Read-only server and OPDS in R4**; multi-user writes only after a single-writer design and a permission model. | Readers and phones need browse/download; editing from a browser is a larger security surface and not v1. | R4 |
| D7 | Plugin host timing | **Built-in plugin kernel in R0.0; external WASM host in R5.** The kernel is the core's shape from the first commit; the WASM host adapts to the same contract. | A plugin API written after the built-ins grow up is a second API shaped around them. The kernel is small enough to build before the custody wire. | R5 |
| D8 | Schema target | **Support Calibre v28+** and keep a migration harness; v27 stays as a fixture, not the target. | Calibre moves; a replacement must open current libraries and refuse old ones with advice. | R1 |
| D9 | Modularity model | **Everything is a plugin, including the core.** `lorebook.core` provides `commands`, `events` and `config`; registrations are revertible effects and dependencies are declared coeffects. No static registries; no privileged subsystem. | The vim analogy is about composability. A core that cannot be unloaded is a hardcoded screen in disguise, and a plugin API that the built-ins do not use is decoration. The Cordis model (DeepSeek Harness / Koishi) is the proven shape; `docs/PLUGIN-KERNEL.md` records the Rust adaptation. | R0 (done); re-check at R5 |

## 8. Success metrics

Each stage has a proof, not a vibe. The numbers are recorded with the command
that produced them.

- **R0:** achieved 2026-12-05 except the webview clause. Kernel suite 9/9;
  `kernel_commands` lists `core.ping`; 100-file fixture scanned with zero
  duplicate rows; one ambiguous pair resolved in the inbox; one vanished file
  shown as missing and healed through `scan.locate`; Calibre 9.19's own
  `calibredb list` sees the managed import; every import/scan action is a
  registered command. The UI path is exercised in `svelte-check` and a
  production build, but not in a painted webview — the current Hyprland session
  is the M1.4 blocker.
- **R1:** 95% of a 100-file mixed EPUB/PDF/CBZ fixture get a title and author
  from the file or the filename; every imported book has a cover or an explicit
  "no cover" state; a 10k-book query baseline is committed; installers exist
  for macOS, Windows and Linux.
- **R2:** template parity cases pass against Calibre's Python; search grammar
  cases pass; a 10k-book FTS query returns snippets within the recorded
  baseline; changing a composite dependency recomputes exactly once.
- **R3:** a TOML profile adds a column, a view, a keybinding and a chain with no
  code change; the palette executes every command; the CLI and UI return the
  same rows; config round-trips.
- **R4:** an OPDS client lists and downloads; a view-only user cannot write; the
  server cannot mutate a read-only library. Calibre sync is explicitly out of
  scope.
- **R5:** a plugin adds a command and a provider; a denied capability is
  refused; a chain runs on a selection and an event; undo restores the state.
- **R6:** a CFI survives a reflow; an exchange suggestion is accepted per field
  with provenance; keyboard and screen-reader paths work.

For performance, the rule is: record the baseline first, then gate on a
regression larger than the measurement noise. Do not invent a millisecond
target before the fixture exists.

## 9. Non-goals

- Calibre's device drivers, news/feeds, store, lending, book editor and content
  downloading.
- Binary compatibility with Calibre plugins.
- Native dylib hot-loading of third-party plugins in v1; built-ins are compiled
  in, external plugins are the WASM host in R5.
- A native mobile client in the first cycle; OPDS is the mobile story.
- Multi-user write access in v1; read-only server first.
- Cloud accounts or hosted sync.
- Shipping analytics by default.
- A fixed menu tree that cannot be reconfigured.

## 10. Relationship to M1-M14

The existing M1-M14 table in `SPECIFICATION.md` is a feature inventory, not the
current sequence. The mapping:

| Existing | Roadmap |
|---|---|
| M1 Core, M2 Storage, M3 Curation | R0 base; the backend is built, the wire is R0 |
| M4 Search, M5 Templates, M6 Columns | R2 |
| M7 Plugin host, M8 Built-ins, M10 Action chains | Built-in kernel R0.0 (done); external WASM host and built-ins R5 |
| M9 Instance sync, M12 Analytics | Optional / R6, not core |
| M11 Reading progress, M14 Readers/writers | R6 |
| M13 Content server | R4, optional read-only first |

M1.4 remains the one environment-blocked check: the app launches and maps a
window, but WebKitGTK does not paint under the current Hyprland session. That is
a display-environment fact, not a code milestone, and it does not block R0's
backend or CLI proof.
