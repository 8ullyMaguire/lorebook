# Lorebook — Implementation Plan

**Status:** R0-R6 are built and verified for the current scope. `v0.1.0` is
published with signed updater artifacts, a validated `latest.json`, and a
bit-reproducible release binary. External gaps remain: OS notarisation/
Authenticode, Linux aarch64, and a live update install from an older build.
This plan is the execution contract for P0, R0 and M1-M3; later stages have
detail sections. The 2026-12-05 direction is a general, configurable Calibre
replacement; see `docs/ROADMAP.md` for the sequence,
`docs/PLUGIN-KERNEL.md` for the plugin runtime, `docs/REMAINING.md` for the
authoritative open-items list, and `docs/SPECIFICATION.md` for the direction
note.

**Historical slice labels.** Some older sections below are still headed
`PARTIAL` because they record a first slice that later sections superseded
(for example R2.2b/R2.2c and R3.2b). Treat `docs/REMAINING.md` as the current
status; use the section text for implementation detail and evidence.

**How to use this document.** Work the milestones in order. Each task names exact
files, gives complete code, and ends with a verification command and its expected
output. Run the verification. If it does not print what is stated, stop and fix
before moving on — do not proceed on the assumption it will pass later.

**Spec precedence.** `docs/SPECIFICATION.md` is authoritative for *what* and
*why*. This plan is authoritative for *sequence and verification*. Where they
conflict, the spec wins, and the conflict is corrected in the same commit
(spec §2). Where this plan is silent, the spec decides. The 2026-12-05 product
direction and stage order live in `docs/ROADMAP.md`; it supersedes the old
"M1 only" scope, not the Calibre compatibility rules.

**Core rule, inherited from the spec and not to be broken:** Calibre's own
tables are read and written **unmodified**. Everything Lorebook needs that
Calibre does not have lives in additive, namespaced tables
(`crates/lorebook-calibre/src/additive.sql`).

---

## Current state, verified 2026-12-05

Verified by inspection and a test run on 2026-12-05. These are facts about the
tree, not intentions.

- Branch `m3-2-dedupe`. The R1.2 extraction slice is committed with this plan
  update (2026-12-05).
- **320 tests pass** (`cargo test --workspace`): 320 passed, 0 failed, 3
  ignored (the 10k performance gate and two metadata-network tests). By
  binary: app 3; builtins 6; calibre unit 21 + composite 3 + fts 1 + interop
  31 + matches_calibre 3 + meta_view 12 + reading 2 + schema 3 + search 9;
  CLI 4; core 8; extract 12; kernel 17; library plugin 1 unit + 35
  integration; metadata 12; OPDS 3; parse 9; profile 9; scan 22 unit + 33
  integration; scan plugin 9; template 12; WASM 17; plugin SDK 3; first-party
  plugins 20.
- `cargo clippy --workspace --all-targets` is warning-free; `svelte-check` is
  clean and the UI production build succeeds.
- Crates existing: `lorebook-core` (types, BLAKE3 hashing),
  `lorebook-calibre` (Calibre interop, SQL functions, additive schema),
  `lorebook-parse` (filename parser, 33 cases), `lorebook-extract` (embedded
  metadata and covers), `lorebook-scan` (scan,
  dedupe, inbox, resolve, import), `lorebook-kernel` (plugin runtime, services,
  `CorePlugin`), `lorebook-library-plugin` (`lorebook.library`),
  `lorebook-scan-plugin` (`lorebook.scan`), `lorebook-interop-check`.
- The Tauri shell and SvelteKit UI exist: open/create a library, page books,
  one book's detail, a metadata editor (title, authors, series/index, tags,
  publisher, languages, identifiers, comments), a cover picker, scan a folder,
  Inbox pairs with merge/keep-separate/defer, missing files with a "locate file"
  action, and an explicit "import to Calibre" action.
- **M1.4 is verified under Xvfb (2026-12-05):** `Xvfb :99` plus Vite on
  `127.0.0.1:1420` and the debug binary paints the welcome screen; the
  screenshot is `/tmp/lorebook-live-ellipsis.png`. Hyprland still paints
  nothing, so that display path is unverified, but the webview itself runs.
- **M2 is built:** content hashing, incremental scan, `book_sources`,
  missing-file state, symlink policy.
- **M3.1 is built (2026-09-29):** `crates/lorebook-parse`, 33-case table,
  measured against Calibre's save format. The scan now calls it.
- **M3.2 and M3.3 are built:** dedupe decisions, `inbox_items`, transactional
  merge, keep-separate and defer. The scan calls `dedupe_decision` and
  `propose_pair` after every scan.
- **The kernel, library and scan are plugins.** `lorebook.library` owns the
  open library and provides `LibraryService`; `lorebook.scan` depends on it and
  registers `scan.*`. The Tauri shell loads core → library → scan; every Tauri
  library/scan command is a thin adapter over a kernel command id.
- **R0 is complete:** the live webview check now passes under Xvfb; the
  locate-file action and the real `calibredb list` gate are built and recorded
  below.
- **R1.1 is built:** read-only opens use SQLite's own flag, a 5s busy timeout,
  and no additive-schema write. The library/scan plugins refuse writes, and the
  UI shows the mode and hides write actions.

### What M1-M3 already give us, and what they do not

`lorebook-calibre` can open and create libraries, and read/write books, authors,
tags, series, identifiers and formats in Calibre's own tables. `lorebook-scan`
can walk a folder, hash files, avoid duplicates by content, mark missing files
and record sources. `lorebook-parse` can turn a filename into title/author/
series/index. `lorebook-scan::inbox` can store and resolve an uncertain pair.

**Not yet:** bulk operations; search,
templates, custom columns, providers, readers. R0's
custody path now runs from a file on disk to embedded-or-parsed metadata, a
dedupe pair in the inbox, and a managed copy with a cover Calibre can open.
R1-R6 in `docs/ROADMAP.md` cover the rest.

### Verified Calibre facts this plan depends on

Established by reading Calibre 9.15 source, not assumed. Full detail and
re-verification instructions in `docs/CALIBRE-PROVENANCE.md`.

| Fact | Consequence for this plan |
|---|---|
| `books_insert_trg` calls `title_sort()`, `uuid4()` | We must register both before any write, or every insert fails. Done in `functions::register`. |
| `books_insert_trg` also overwrites `sort` | Never pass `sort` expecting it to stick. Computed columns are Calibre's. |
| `identifiers` is `UNIQUE(book, type)` | One identifier per scheme per book. A second one *replaces*. |
| `data` is one row per format, never a path | A path only exists in our `book_sources`. A Calibre-created book legitimately has none. |
| `meta` is a VIEW, not a table | Calibre's UI reads it. A library without it opens but displays nothing. |
| Schema version is `PRAGMA user_version = 27` | `create_library` must set it or Calibre treats the library as ancient and re-migrates it. |
| `books_pages_link` is maintained by a trigger | Do not insert into it manually. |

---

## P0 — Plugin kernel (DONE 2026-12-05)

**Goal:** a runtime where the core is a plugin, registrations are revertible, and
dependencies activate/deactivate the graph without a restart. This is the
foundation for R0-R6, not a later feature; see `docs/PLUGIN-KERNEL.md`.

**Files:**

- `crates/lorebook-kernel/Cargo.toml` — depends on `serde`, `serde_json`,
  `thiserror`, `tracing`.
- `crates/lorebook-kernel/src/lib.rs` — `Plugin`, `Context`, `Kernel`,
  `KernelError`, `ServiceName`, `Effect`.
- `crates/lorebook-kernel/src/services.rs` — `CommandRegistry`,
  `CommandSpec`, `CommandInvocation`, `EventBus`, `ConfigStore`.
- `crates/lorebook-kernel/src/core_plugin.rs` — `CorePlugin`, providing
  `commands`, `events`, `config`.
- `crates/lorebook-kernel/tests/kernel.rs` — 9 contract tests.
- `src-tauri/src/lib.rs` — `AppState` loads `CorePlugin`; `kernel_commands`
  and `kernel_invoke` expose the registry.
- Root `Cargo.toml` — `crates/lorebook-kernel` is a workspace member.

**API (implemented):**

```rust
pub trait Plugin: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    fn dependencies(&self) -> &'static [ServiceName] { &[] }
    fn provides(&self) -> &'static [ServiceName] { &[] }
    fn apply(&self, ctx: &Context) -> Result<(), KernelError>;
}

// inside apply
ctx.provide("commands", CommandRegistry::new())?;
let commands = ctx.require::<CommandRegistry>("commands")?;
commands.register(CommandSpec::new("my.command", "…"), handler)?;
let commands = commands.clone();
ctx.effect(move || { commands.unregister("my.command"); });
```

**Semantics implemented:**

- A plugin with unsatisfied dependencies stays `Loaded`; a provider load
  activates it.
- Unloading a provider deactivates dependents first, deepest first, then the
  provider; each plugin's effects run LIFO.
- Duplicate plugin names, duplicate services, undeclared services, service type
  mismatches and dependency cycles are refused with typed errors.
- A failed `apply` runs every effect it registered before failing and is not
  left active.
- `CommandRegistry`, `EventBus` and `ConfigStore` are services; none is a
  `static`.

**RED:** with only an empty `lib.rs`, the integration test fails to compile
with `unresolved imports ... no 'CorePlugin' in the root ... no 'Kernel' in the
root`.

**GREEN:**

```
$ CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook \
    cargo test -p lorebook-kernel --test kernel
running 9 tests
test a_failed_apply_runs_the_effects_it_registered ... ok
test a_plugin_cannot_provide_a_service_it_did_not_declare ... ok
test a_plugin_command_disappears_when_the_plugin_is_unloaded ... ok
test a_dependency_cycle_is_reported_without_activating_either_plugin ... ok
test a_dependent_waits_for_its_service_and_is_reverted_before_the_provider ... ok
test a_service_type_mismatch_is_an_error_not_a_panic ... ok
test core_is_a_plugin_and_provides_commands_events_and_config ... ok
test duplicate_service_registration_is_refused_and_rolls_the_plugin_back ... ok
test effects_revert_in_lifo_order ... ok
test result: ok. 9 passed; 0 failed
```

**Mutation check:** removing `.rev()` from `revert_effects` makes
`effects_revert_in_lifo_order` fail with `left: ["first", "second"]`; the test
is not decorative. Restored immediately.

**Wiring check:** `cargo check -p lorebook --lib` succeeds; `AppState::default`
loads `CorePlugin`; `kernel_commands` and `kernel_invoke` are registered in
`tauri::generate_handler!`.

**Done after P0:** `lorebook.library` and `lorebook.scan` were migrated in the
same R0 slice; see the R0 section below. External WASM plugins and capabilities
are still R5.

---

## R0 — Custody wire (DONE 2026-12-05)

**Goal:** a real folder becomes curated books, with an inbox for uncertainty,
and Calibre can open the result. Every action is a kernel command.

**Files:**

- `crates/lorebook-scan/src/lib.rs` — `record_file` calls
  `lorebook_parse::parse` and attaches title/author/series/tags;
  `propose_dedup_pairs` compares books with `dedupe_decision` and calls
  `propose_pair` once per pair; `import_source`, `import_book`, `ImportMode`,
  `ImportOutcome` copy into the Calibre book layout.
- `crates/lorebook-scan/src/resolve.rs` — `propose_pair` and `resolve_pair`
  take `&Connection` and use `unchecked_transaction`, so the scan plugin can
  call them through the library service without a second connection.
- `crates/lorebook-library-plugin/` — `LibraryPlugin` (`lorebook.library`),
  `LibraryService`, DTOs, six library commands, unload test.
- `crates/lorebook-scan-plugin/` — `ScanPlugin` (`lorebook.scan`), scan, inbox,
  resolve, missing, import, import-book and adopt commands.
- `src-tauri/src/lib.rs` — loads core → library → scan; Tauri commands are
  adapters over `CommandRegistry::invoke`.
- `ui/src/lib/api.ts`, `ui/src/lib/inbox.svelte.ts`,
  `ui/src/routes/+page.svelte` — scan, Inbox, missing files, import action.

**Command surface (all registered):**

| Command | What it does |
|---|---|
| `scan.run` | Scan a folder; parse filenames; record reference sources; propose dedupe pairs. |
| `scan.inbox` | Unresolved pairs plus single-file items, with titles and evidence. |
| `scan.resolve` | `merge`, `keep_separate` or `defer` one pair. |
| `scan.missing` | Sources whose file is gone. |
| `scan.locate` | Re-point a missing source; format must match, bytes must match unless `force`. |
| `scan.import` | Import one source; `managed` (default), `symlink` or `reference`. |
| `scan.import_book` | Import every usable source of one book. |
| `scan.adopt` | Low-level copy to an explicit destination. |

**Verified:**

```
$ CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook \
    cargo test -p lorebook-scan --test scan
running 28 tests
...
test result: ok. 28 passed; 0 failed
```

The scan integration suite includes a 100-unique-file scan (`100` books, `100`
sources, `0` duplicate hashes), parsed metadata, one-pair proposal, no
re-proposal on rescan, an answered pair staying answered, managed / symlink /
reference imports, three locate cases (heal, hash mismatch with and without
`force`, format refusal), and `calibredb list` reading a managed import.

```
$ cargo test -p lorebook-scan-plugin
running 7 tests
...
test result: ok. 7 passed; 0 failed
```

**Mutation check:** replacing the `pair_is_known` guard with `if false` makes
`same_work_different_files_are_proposed_once_even_after_a_rescan` fail with
`left: 1, right: 0`; restored immediately. The dedupe pass is not decorative.

**Managed import layout:** a scanned `Author - Title.epub` becomes
`books.path = "Author/Title (1)"`, `data.name = "Title - Author.epub"`, and the
file is copied under the library root. The copy is written to a temporary name
and renamed, so a failed import cannot leave a half-written book. The test
asserts the bytes and both Calibre columns.

**Live webview (2026-12-05).** Under Hyprland WebKitGTK paints nothing, so the
check moved to Xvfb. `setsid Xvfb :99 -screen 0 1440x900x24`, Vite on
`127.0.0.1:1420`, then
`DISPLAY=:99 XDG_CONFIG_HOME=/tmp/lorebook-xvfb-config ... /home/alvaro/.cargo-target/lorebook/debug/lorebook`;
`DISPLAY=:99 import -window root /tmp/lorebook-live.png` captured the welcome
screen. The first capture exposed a real UI bug: eight Svelte text nodes
contained `\u2026`, which is a literal backslash sequence outside a JS string,
so the buttons read `Open library\u2026`. Replacing them with `…` and
re-capturing (`/tmp/lorebook-live-ellipsis.png`) shows `Open library…` and
`Create library…`. The checkbox, subtitle and both actions paint; the native
dialog was not driven from the screenshot. Hyprland itself remains unverified.

`calibredb` gate closed on 2026-12-05: Calibre 9.19's `calibredb list` reads the
managed import with the title and author intact. Locate closed the same day:
`locate_source` refuses a format change and, without `force`, a content-hash
change; the UI's "locate file" action retries only after the user confirms the
mismatch.

---

## R2.5 — Column editor, layout slice (DONE 2026-12-05)

`column_layout` is an additive table storing position and visibility per
label; `arrange_columns` writes it in one immediate transaction and refuses an
unknown label before changing anything. `rename_custom_column` changes the
display name while keeping Calibre's stable label. `column.arrange` and
`column.rename` are kernel commands; the column manager has ↑/↓, hide/show,
rename and delete controls.

**Proof:** `cargo test -p lorebook-calibre --test composite column_layout` →
1 passed; `cargo test -p lorebook-library-plugin --test library columns_can_be`
→ 1 passed; full workspace 213 passed, clippy clean, svelte-check 0/0, UI
build ok. Mutation: neutralising the existence check lets an unknown label be
arranged and the test fails; restored.

**Composite template editing (2026-12-05):** `column.set_template {label,
template}` retunes an existing composite column. The label must name a
composite column and the template passes the same parse-before-write check as
creation; other `display` keys are preserved. `custom_values` immediately
renders the new template, and the column manager has a `template` button for
composite rows.

**Proof:** `composite_columns_are_a_kernel_command_with_a_template` now renders
`DUNE [01]`, retunes to `Dune by unknown`, re-renders, and asserts that a bad
template and a non-composite column are both refused. Workspace 253 passed,
clippy clean, svelte-check 0/0, UI build ok. Mutation skips the composite check
and the non-composite refusal fails.

**Per-column formats (2026-12-05).** `column.set_format {label, dateFormat |
numberFormat}` stores Calibre's `display.date_format` / `display.number_format`
without replacing other keys. Date formats accept `yyyy`, `yy`, `MMMM`, `MMM`,
`MM`, `dd` and the usual separators; number formats accept the `{0:04d}` /
`{0:.2f}` shape. The wrong datatype and an unsupported token are refused before
the row is written. `list_custom_columns` now returns both fields, and the UI
renders them in the table and detail pane; the column manager has a `format`
button for datetime, int and float columns. Proof:
`cargo test -p lorebook-calibre --test interop column_display` → 1 passed (a
previous `make_category` key survives the edit), and
`cargo test -p lorebook-library-plugin column_set_format` → 1 passed (the
command writes, lists and refuses the wrong type). Workspace 272 passed,
clippy clean, svelte-check 0/0, UI build ok. Mutation replaces `display`
instead of merging it and the `make_category` assertion fails; restored.

**Built-in display templates (2026-12-05).** `[ui.columnTemplates]` in a
profile maps a built-in column name to a template. The merged profile is read
once per page, templates are parsed before the query, and each book carries a
`display` map rendered from its own title, authors, tags, series, formats and
metadata. `library.list`, `book.search` and `library.get` all return it; the
table and detail pane prefer the rendered value and fall back to the raw one.
A malformed template is a profile error naming the column, not a blank cell.
Drag-to-reorder for custom columns uses `column.arrange` from the previous
slice. Proof: `cargo test -p lorebook-profile built_in_column` → 1 passed;
`cargo test -p lorebook-library-plugin built_in_column` → 1 passed (uppercase
title, underscore author, `Dune #1` series through both list and get); forcing
`with_display` to return early fails that test; workspace 279 passed, clippy
clean, svelte-check 0/0, UI build ok.

**No datatype editing, by parity.** Calibre's own edit dialog disables the
type box once a column exists (`create_custom_column.py`: `self.column_type_box.setEnabled(False)` in the edit branch); changing storage means creating a replacement column and migrating values. Lorebook matches that surface rather than inventing a mutation Calibre itself refuses. Proof: the upstream source check above; no Lorebook command advertises a type change.

---

## R2.4 — Template language and composite columns (DONE 2026-12-05)

`lorebook-template` is a fixed-registry language: literal text, `{field}`,
`{field:function(args)}` chains with `|`, numeric formats such as
`0>2.0f`, and `{{`/`}}` escapes. The registry is uppercase, lowercase,
titlecase, capitalize, trim, substr, default/ifempty, `first_matching_cmp`,
round, strlen, contains, startswith, endswith, replace, mod,
format_number, select, list_count and list_item, exposed as the 20-entry
`FUNCTIONS` contract. Templates are validated at parse time, so an unknown
function or bad format is an error before anything is stored.

`create_composite_column` writes a Calibre composite `custom_columns` row
with `display.composite_template` and no value table, exactly Calibre's shape.
`custom_values` renders the template per book from the `meta` view. The column
manager gains a composite datatype and template field.

**Proof:** `cargo test -p lorebook-template` → 6 passed;
`cargo test -p lorebook-calibre --test composite` → 1 passed; the kernel
command test `composite_columns_are_a_kernel_command_with_a_template` → 1
passed; full workspace 211 passed, clippy clean, svelte-check 0/0, UI build
ok. Mutation: removing the parse-before-insert makes the invalid-template
assertion fail; restored.

**Comparisons (2026-12-05).** `first_matching_cmp(limit, result, ..., default)`
returns the result for the first limit greater than the field's numeric value,
else the trailing default; the field itself is the implicit left side, so
`{word_count:first_matching_cmp(1000,"short",50000,"medium","long")}` works
without a nested expression syntax. Arguments are validated at parse time
(odd count, at least one limit/result pair), and a non-numeric value falls back
to the default rather than erroring a rendered cell.

**Proof:** `cargo test -p lorebook-template` → 7 passed: the 1200-word fixture
is medium, 1200 against 500/999 is long, and a malformed call is a parse
error. Workspace 260 passed, clippy clean. Mutation skips the comparison loop
and the result is `long` instead of `medium`; restored.

**Imported `program:` templates (2026-12-05).** Calibre stores composite
templates as `program: first_matching_cmp($#word_count, ...)`. `parse_program`
translates that common shape (and a bare `$#field`) into the fixed registry,
and the composite context now includes scalar custom columns, so an imported
`#length` column renders instead of blank. Unsupported `program:` forms are a
visible error, not a silently empty cell.

**Proof:** `cargo test -p lorebook-template calibre_program` → 1 passed (the
`$#word_count` program renders medium and an unknown program errors);
`cargo test -p lorebook-calibre --test composite` → 2 passed, including a real
custom int column read through the program template. Workspace 262 passed,
clippy clean. Mutation skips scalar custom columns in the context and the
length assertion fails (`left: "long" right: "medium"`); restored.

**Loops (2026-12-05).** `parse_program` accepts the common GPM loop shape
`for <var> in $<field>: ... rof`. The body supports `$field` references, quoted
literals and `&` concatenation; a multi-value field is split on `&` for authors
and `,` for other fields, and the body is rendered once per item with the loop
variable bound. The same template can be stored in a composite column and
rendered by `custom_values`. Other GPM forms remain a parse error rather than a
silently empty cell. Proof: `cargo test -p lorebook-template` → 9 passed;
`cargo test -p lorebook-calibre --test composite a_composite_loop` → 1 passed
(tags `Space Opera` and `Adventure` render `Space Opera / Adventure /`);
workspace 274 passed, clippy clean, svelte-check 0/0, UI build ok. Mutation
takes only the first list item and the composite assertion fails; restored.

**Comparison and string functions (2026-12-05).** The fixed registry now also
carries `strlen`, `contains`, `startswith`, `endswith`, `replace`, `mod` and
`format_number`. The boolean functions return Calibre's `"1"`/empty shape and
take one quoted argument; `replace` takes two; `mod` and `format_number` fall
back to the original text on a non-number rather than emptying a cell. Every
arity is validated at parse time. Proof: `cargo test -p lorebook-template`
→ 10 passed; negating `contains` fails the fixture assertion; workspace 277
passed, clippy clean, svelte-check 0/0, UI build ok.

**Identifier and list functions (2026-12-05).** `select(key)` reads Calibre's
`id:value, id:value` identifier shape and matches the id case-insensitively;
`list_count(separator)` and `list_item(index, separator)` split a multi-value
field, with negative indexes counting from the end and an out-of-range index
rendering empty. A lone comma is accepted as the separator argument, and quoted
commas no longer split into extra arguments. `BookDto.display` now seeds
`identifiers` from the book's metadata, so `{identifiers:select(isbn)}` works
in a display template.

**Proof:** `cargo test -p lorebook-template` → 11 passed (identifier lookup,
case folding, missing scheme, comma separator, negative index, out-of-range);
`cargo test -p lorebook-library-plugin built_in_column_templates` → 1 passed
with `identifiers = "{identifiers:select(isbn)}"`; workspace 284 passed, clippy
clean, svelte-check 0/0, UI build ok. Mutation drops the key comparison in
`select` and the missing-scheme assertion fails; restored.

**Chain steps (2026-12-05).** `chain.run` and `chain.run_saved` accept an
optional `context` map and render `{field}` templates in string arguments
recursively; a string that is not a valid template passes through unchanged, so
JSON payloads with braces are safe. This is the chain-step template surface the
roadmap listed.

**Proof:** `cargo test -p lorebook-library-plugin chain_steps_render` → 1
passed (a chain sets title `{title:uppercase()}` from context and reads back
`DUNE MESSIAH`); replacing `render_chain_value` with a passthrough fails the
assertion; restored. Workspace 286 passed, clippy clean.

**Scope decision:** the fixed registry is Lorebook's 20-function contract, not
a port of Calibre's full General Program Mode. The metadata mapping surface is
the profile `[ui.columnTemplates]` (display) and `[ui] saveTemplate`
(save-to-disk); Lorebook does not write Calibre plugboard files. Unsupported
functions fail at parse time instead of rendering an empty cell.

---

## R2.2 — Full-text search, metadata slice (PARTIAL 2026-12-05)

An additive FTS5 virtual table `book_fts` (rowid = Calibre book id) indexes
title, authors, series, tags, comments and publisher. `fts.rebuild` reindexes
the whole library in one transaction; `fts.index_book` refreshes one book and
is called after a metadata edit, an import, a merge and a trash. `fts.status`
reports indexed vs book counts and whether the index is stale; `fts.search`
returns hits with a plain-text `[term]` snippet. The UI has a full-text toggle
with the indexed/book counts and a reindex button.

**Proof:** `cargo test -p lorebook-calibre --test fts` → 1 passed;
`cargo test -p lorebook-library-plugin --test library full_text` → 1 passed;
full workspace 203 passed, clippy clean, svelte-check 0/0, UI build ok.
Mutation: forcing `stale: false` makes the status assertion fail
(`indexed: 0, books: 3, stale: false`); restored.

**Still open:** EPUB chapter and PDF text-layer extraction, per-book indexing
status and progress, running the index off the UI thread, and FTS over
descriptions that only exist after extraction. The metadata slice is real;
the book-text half of the R2 checkbox is not.

---

## R2.3 — Tag browser and virtual libraries (PARTIAL 2026-12-05)

`facet_counts` returns name, book count and dot-depth for authors, tags,
series, publishers, languages and formats; `browse.facets` exposes one facet
at a time and the UI renders a six-section browser, indenting names by their
dot depth, with each value running an exact field search. Counts are exact
(distinct books per value), not sums of child nodes.

`virtual_libraries` runs every saved search and reports its current match
count; the saved-search chips show that count. `library.virtuals` is the
kernel command.

**Proof:** `cargo test -p lorebook-calibre --test search` → 7 passed;
`cargo test -p lorebook-library-plugin --test library facets_and` → 1
passed; full workspace 201 passed, clippy clean, svelte-check 0/0, UI build
ok. Mutation: forcing facet `depth` to 0 makes the nested tag assertion fail
(`left: 0 right: 1`); restored.

**Column colouring (2026-12-05).** Profiles carry `[[colors]]` rules: a column,
a small condition (`eq`, case-insensitive `contains`, numeric `gte`/`lte`), a
value and a CSS colour. The five `reading_status` rules from the specification
are the defaults, so a new profile colours statuses out of the box. Global and
library layers merge by `(column, op, value)`, letting a library retune one
colour without redeclaring the set. The book-detail pane applies the first
matching rule to each custom value.

**Proof:** `cargo test -p lorebook-profile colour_rules` → 1 passed: a library
overrides `Read`, keeps the other four defaults, and the numeric and contains
conditions match as documented. Workspace 258 passed, clippy clean,
svelte-check 0/0, UI build ok. Mutation makes an override a no-op and the
`Read` assertion fails (`left: "#98c379" right: "#00ff00"`); restored. The
table-cell pass is UI-only and checked by svelte-check and the production
build.

**Table colouring (2026-12-05).** The same first-match rule colours the table
cell when a view displays a custom column, so `reading_status` is colour-coded
both in the detail pane and in the list.

**Resolved (2026-12-05):** parent aggregation, counts, hierarchy, colouring
and virtual-library counts are implemented. The old "count/tag combine modes"
phrase does not name a Calibre feature; `grep -rn -i "combine.*mode\|mode.*combine"
src/calibre/gui2/tag_browser src/calibre/db` exits 1, and Calibre exposes
hierarchy, counts and sort modes. The phrase was removed from the spec rather
than inventing a switch. Virtual libraries as a saved query are the shipped
form; a column/layout preset is not required.

---

## R2.1 — Search parser, first slice (PARTIAL 2026-12-05)

`lorebook-calibre::search` is a tokenizer + recursive-descent parser + SQL
compiler. Grammar: `or`, implicit/`and`, `not`, parentheses, bare terms and
`field:value`. Operators are `:` (case-insensitive contains), `=`, `!=`, `<`,
`<=`, `>`, `>=`. Fields: title, author(s), tag(s), series, publisher,
comments, format(s), isbn, identifier, language, path, id, rating,
series_index, pubdate/timestamp/modified/date, and `#label` custom columns
(non-composite). Values are always parameters; only a custom column's numeric
id is interpolated, after a parameterised label lookup.

Bare terms search title, authors, series, tags, comments and publisher.
Numeric fields reject non-numbers; unknown fields and composite columns are
errors with messages, never empty result sets. `book.search` is the kernel
command, `search_books` the Tauri adapter, and the library page has a search
form showing the match count.

Saved searches live in the additive `saved_searches` table. Saving validates
by compiling the query, so an unknown field cannot be stored; the same name
replaces the query. `search.saved/save/delete` are kernel commands and the
search bar shows saved chips with a delete control. Opening a writable library
now applies the additive schema, so a library created before this table gains
it without a scan.

**Proof:** `cargo test -p lorebook-calibre --test search` → 5 passed;
`cargo test -p lorebook-library-plugin --test library book_search` → 1 passed
and `saved_searches_are_kernel_commands` → 1 passed; full workspace 198
passed, clippy clean, svelte-check 0/0, UI build ok. Mutations: removing the
contains→`LIKE` wrapping makes `author:gibson` empty; removing the compile
step in `save_search` lets `nosuchfield:x` be stored. Both go red; restored.

**Still open in the search box:** Calibre's `search:` and `@` prefixes, date
ranges/years, the full field alias table, and FTS. The parser is intentionally
not Calibre's Python parser ported line by line; it is a smaller grammar with
the same surface for the common queries.

---

## R1.10 — Packaging proof (DONE 2026-12-04)

One test builds the whole product shape: 34 real EPUBs with embedded title,
creator, ISBN and a manifest cover; 33 minimal PDFs; 33 CBZs with a page
image. It scans (100 books, 100 sources, no errors), imports every source into
the managed library, and asserts 100 books, 67 covers (every EPUB and CBZ),
34 embedded titles (filename never wins) and 34 author links.

**Proof:** `cargo test -p lorebook-scan --test scan a_hundred_mixed -- --nocapture`
→ `packaged 100 mixed books in 5465 ms (18.3 books/s)`, test passed. Mutating
the cover write (`let warnings: Vec<String> = Vec::new();`) makes it fail with
`left: 0 right: 67`; restored.

**Calibre oracle (2026-12-05).** The same test now asks the Calibre CLI to
open the packaged library: `calibredb list --library-path <fixture>` must exit
0 and list `Packaged EPUB 1`. On a host without `calibredb` the rest of the
packaging proof still runs; this host has calibre 9.19 and the assertion
passes. That is one generated library, not every library a user can write.

The fixture caught a real fixture bug first: EPUB `meta name="cover"` points at
a manifest **id**, not a filename. With the wrong id the EPUB covers were
silently absent and only the CBZ covers were written; the test's exact count is
what surfaced it.

---

## R1.9 — Distribution (DONE 2026-12-05)

`.github/workflows/ci.yml` runs fmt, clippy, the full Rust suite and the UI
check/build on Linux, macOS and Windows for every push and pull request, plus a
tag-only bundle job for x86_64 Linux, aarch64 macOS and x86_64 Windows. The
release binary builds locally; the reproducibility gate builds it twice and
compares SHA-256.

**Signing and updater (2026-12-05).** The Tauri updater keypair was generated
at `~/.tauri/lorebook.key` (private, mode 600) and
`~/.tauri/lorebook.key.pub`; the public key is committed in
`src-tauri/tauri.conf.json`, the two signing secrets are set on
`8ullyMaguire/lorebook`, `bundle.createUpdaterArtifacts` is true, and
`tauri_plugin_updater` is registered in `run()`. The release job uses
`tauri-apps/tauri-action@v1` to sign, upload and create a draft release with
`latest.json`; `validate-release` checks the draft before `publish-release`.

**Proof:** `cargo tauri build --no-bundle` exit 0; workflow run `47526621875`
passed `test`, `plugins`, `reproducible`, all three release builds,
`validate-release` and `publish-release`; `v0.1.0` is published with 14 assets;
`node tools/validate-latest.mjs` against the published assets prints
`latest.json ok: 3 platforms, 14 assets`; the public endpoint serves `0.1.0`.
Tauri CLI v2.13.0 is installed at `~/.local/share/cargo/bin/cargo-tauri`.
`node --test tests/release-config.test.ts` guards the artifact flag, endpoint,
public-key shape and CI secret names; `tests/release-manifest.test.ts` guards
missing platforms/assets/signatures and wrong-tag URLs.

**Still external:** OS notarisation/Authenticode, Linux aarch64 and a live
install round trip from an older installed build. The release binary is
bit-reproducible (`c88c073e...`).

---

## R1.8 — 10k performance baseline (DONE 2026-12-04)

A committed, executable baseline: `cargo test -p lorebook-calibre --test
performance -- --ignored --nocapture` builds 10,000 books with authors in one
transaction and records insert throughput, cold open, warm paging and a deep
offset page. Results and hardware are in `docs/perf-baseline.md`; the gate
(warm page < 1 s, cold open < 5 s) was fixed before the run and is two orders
of magnitude above the measured values (1 ms / 2 ms). Setting the gate to 0
fails the test, then restored. No source change was needed: the baseline is
evidence that the current queries and indexes are sound.

---

## R1.7 — Library modes and schema harness (DONE 2026-12-05)

**Recent libraries.** Every successful open or create prepends the path to
`$XDG_DATA_HOME/lorebook/recent.json` (20 entries, deduplicated,
`LOREBOOK_RECENT_FILE` overrides it for tests). `library.recent` returns it and
the chooser lists it. A missing or corrupt file is an empty list, never an open
failure.

**Schema migration harness.** The real gate is `interop_with_calibre.sh` section
8: create a v27 library with our code, let Calibre 9.19 open it (which upgrades
to v28), then read, write and verify through our code and read the new book back
with `calibredb`. Result: `v27 -> v28`, book written after the upgrade is visible
to Calibre. **Proof:** `bash crates/lorebook-calibre/tests/interop_with_calibre.sh`
→ `interop: 15 passed, 0 failed`.

**Read-only and busy-timeout** were already R1.1.

**Several libraries open (2026-12-05).** `LibraryService` keeps a map of open
connections with one active path. `library.open`/`library.create` add and
activate, `library.switch {path}` changes the active library without reopening
metadata.db, `library.open_list` reports the paths (active first) and
`library.close` removes only the active connection. Switching clears undo
history, because changesets are only valid for the database they came from.

**Proof:** `cargo test -p lorebook-library-plugin two_libraries` → 1 passed:
two libraries are created with one book each, switching returns to the first
book, `library.open_list` has two entries with the active first, and closing
the active library leaves the second switchable. Workspace 254 passed, clippy
clean. Mutation clears the map on create and the switch reports "not open".

**Windows and UNC paths (2026-12-05).** The stem splitter accepts `/`, `\\` and a
mixed path, so a drive path or a UNC share yields the filename rather than the
whole path. Tests cover `C:\\Users\\...\\Author - Title (Series #1) (1965)
[tag].epub`, a mixed-separator path, and `\\server\\share\\Author - Title.epub`.

**Proof:** `cargo test -p lorebook-parse` → 11 passed (2 new); workspace 256
passed, clippy clean. Mutation removes `\\` from the split set and the Windows
author becomes `C:\\Users\\...\\Frank Herbert`.

**Version floor (2026-12-05).** D8 says support current Calibre and keep v27
as a fixture; v27 is now the oldest layout the open path accepts
(`MINIMUM_SCHEMA_VERSION = 27`). A v25/v26 library is refused with
`UnsupportedSchema` and advice to open it once with a current Calibre, rather
than read through queries written for a different column set. This is the
explicit decision that replaces the v25/v26 fixture work.

**Proof:** `cargo test -p lorebook-calibre --test interop
refuses_a_library_older_than_the_supported_schema` → 1 passed: a real v27
fixture with `PRAGMA user_version` set to 26 returns
`UnsupportedSchema { found: 26, minimum: 27 }`. Mutation disables the version
check and the test fails with `got Ok(Connection { ... })`; restored. Workspace
263 passed, clippy clean, svelte-check 0/0, UI build ok.

---

## R1.6 — Metadata providers (DONE 2026-12-05; cover download open)

**A provider is data.** `lorebook-metadata` parses `providers.json` into
`ProviderSpec`: id, name, `requiresKey`, capabilities (covers, subjects,
language, free text), enabled + reason, search URL, cover template, limit,
minimum interval and JSON field paths. Adding a provider is a data edit; there
is no match arm for a provider anywhere.

**The generic adapter** supports the dot-path subset (`volumeInfo.title`,
`industryIdentifiers.0.identifier`, arrays flattened) and maps title, authors,
year, ISBN, language, subjects, id and cover. A spec also carries the HTTP
method, an optional request-body template and headers; body values are
JSON-escaped, so a GraphQL variables object stays valid JSON. Open Library,
Google Books (key), the Library of Congress, Hardcover (key), DNB and K10plus
are live and enabled; Google Books and Hardcover refuse before HTTP without a
key. DNB and K10plus answer SRU with Dublin Core XML, parsed by the same
data-driven field paths (element local names such as `dc:title`) and normalised
into the common suggestion (author roles stripped, ISBN hyphens removed, year
read from the first four-digit run).

**Search and caching:** `metadata.providers` lists the registry;
`metadata.search` asks one provider, with a per-provider minimum interval and a
five-minute in-process cache keyed by (provider, normalised query). Keys are
never cached. The UI has a provider picker, a search prompt and suggestions
that pre-fill the edit form (title, authors, subjects as tags, language, ISBN).

**Verification:** 12 metadata tests (six-provider registry, disabled-reason
fixture, Open Library, Google Books, Hardcover and Dublin Core fixture mapping,
GraphQL POST transport and headers, encoding, missing keys); two live
`--ignored` probes search Open Library and both SRU providers for "dune".
Full suite 270; clippy clean; svelte-check 0/0; UI build ok. Mutation: forcing
the GraphQL request to GET fails the transport assertion; routing XML through
the JSON parser fails the Dublin Core test; both restored.

**Per-field suggestions (2026-12-05).** `metadata.apply {book, suggestion,
fields}` applies only the fields the user picked. A selected title, author list
or language replaces that field; tags merge with the book's existing tags; an
ISBN replaces the old ISBN while every other identifier scheme survives. The
edit carries `expectedModified`, so a book changed between lookup and apply is
refused. The UI shows a `title`, `authors`, `tags`, `language` or `isbn` action
on each suggestion; `use all` still pre-fills the editor form.

**Proof:** `cargo test -p lorebook-library-plugin metadata_apply` → 1 passed:
the first call changes title/tags/ISBN but leaves the old author and language,
the second changes authors/language and leaves the earlier fields, and empty or
unknown field sets are refused. Workspace 265 passed, clippy clean,
svelte-check 0/0, UI build ok. Mutation applies every field regardless of the
selection and the `Old Author` assertion fails; restored.

**GraphQL transport (2026-12-05).** `ProviderSpec` gained `method`, `body` and
`headers`. `a_graphql_provider_posts_the_query_and_maps_search_hits` runs a
local HTTP server, asserts the request is `POST`, carries
`Authorization: Bearer test-key` and a body containing the query, and maps a
Typesense `hits` fixture into a suggestion. Hardcover is enabled against
`https://api.hardcover.app/v1/graphql` with
`data.search.results.hits` / `document.*` paths; without a key it returns
`MissingKey` before any request. Proof: `cargo test -p lorebook-metadata` → 10
passed, 1 ignored. Mutation: sending GET instead of the configured method fails
the request assertions; restored.

**SRU/XML adapters (2026-12-05).** `ProviderSpec.format = "xml"` dispatches to
a Dublin Core parser. The same `fields` map names elements by local name
(`dc:title`, `dc:creator`), so the providers stay data. `parse_body` picks the
parser; `search` reads the response as text instead of forcing JSON. DNB uses
`recordSchema=oai_dc`, K10plus `recordSchema=dc`; both are enabled. Proof:
`cargo test -p lorebook-metadata` → 12 passed, 2 ignored; the live probe
returned five suggestions from each. Mutation: routing XML to the JSON parser
fails with `expected value at line 1 column 1`; restored.

**All six providers are enabled.** DISABLED remains a supported state, tested
with a fixture spec, so a future provider can ship before its adapter.

**Open UX:** choosing among multiple suggestions and downloading a provider
cover during apply are not implemented.

---

## R1.5 — Custom columns (DONE 2026-12-05)

**All non-composite Calibre datatypes:** text, comments, enumeration, series,
rating, int, float, bool, datetime. Composite is refused with a product message
until the template language exists (R2), so the UI never creates a column whose
values nothing can compute.

`custom_columns` is created the way Calibre itself creates it: a normalised
column (text, enumeration, series, rating) gets a `custom_column_N` value table
plus a `books_custom_column_N_link` link table, with Calibre's foreign-key
triggers and both tag-browser views; a scalar column (comments, int, float,
bool, datetime) gets one book-value table. Series links carry the `extra` index.
`is_multiple` is honoured for text only, as Calibre does. Delete marks
`mark_for_delete = 1`; Calibre drops the tables on its next upgrade, which is
safer than half-dropping views and links from here.

**Commands:** `column.list`, `column.create`, `column.delete`, `column.values`,
`column.set`. Values are typed JSON: series is `{name, index}`, multiple text is
an array, bool is true/false, rating is 0-10. Clearing is null/empty.

**UI:** a columns manager (create with datatype and enumeration values, delete
with confirmation) and per-book custom values in the detail pane with typed
editing.

**Verification:** library plugin 15 tests cover all ten datatypes, link-table
creation, clearing, delete marking, a bad label and the composite refusal. Full
suite 178; clippy clean; svelte-check 0/0; UI build ok. Mutation: allowing
composite makes the composite-refusal assertion fail, then restored. External
gate: `calibredb show_metadata 1` on a library this code wrote prints
`Arc: Saga [2]`, `Mood: calm`, `Score: 4` — Calibre reads every value.

---

## R1.4 — Bulk edit, trash and merge (DONE 2026-12-05)

**Bulk edit.** `book.bulk_update` takes `books` and a `BulkEdit` with add/remove
tags, replace publisher, replace series + index, add/remove languages. One
`BEGIN IMMEDIATE` transaction covers every id: all ids are checked before the
first write, so an unknown id refuses the batch instead of leaving half the
selection edited. A value in both add and remove (case-insensitive) is refused
rather than silently picking a side. An empty `setPublisher`/`setSeries` clears
the field; a missing one leaves it alone.

**Trash and restore.** `book.trash` moves a book's directory to
`{library}/.lorebook-trash/`, inserts a payload row into the additive
`book_trash` table, and deletes the Calibre rows in one transaction. A failed
database step moves the directories back. `book.restore` inserts new Calibre
rows, re-applies the payload (authors, tags, publisher, series/index, languages,
identifiers, comments, cover flag, timestamps, uuid), moves the directory to a
fresh Calibre path, and deletes the trash row. `library.trash` lists entries.
Books with no `books.path` (reference imports) restore as metadata only; their
external files are never touched.

**UI:** checkbox multi-select with a page select-all, a bulk-edit form, a
confirmed trash action, and a trash view with restore.

**Merge with preview.** `book.merge_preview` diffs two books: titles, authors,
tags, publisher, series and comments where both sides differ, plus the formats
each holds. Two books holding the same format are refused with the format
named, because merging would have to drop one of two real files.
`book.merge` then moves the loser's data rows and files into the keeper's
directory, fills blank metadata, unions authors/tags/languages, copies
identifiers whose scheme the keeper does not have, copies the loser's cover
only when the keeper has none, and deletes the loser last so Calibre's delete
trigger cleans the link rows. A missing file is a warning, not a failed merge;
format overlap is refused before any change.

**Verification:** library plugin 14 tests; full suite 177; clippy clean;
`svelte-check` 0/0; UI build ok. Mutations: skipping the trash directory move
fails the restore test; disabling the format-overlap check fails the merge
preview test; both restored.

---

## R1.3 — Book metadata editor (DONE 2026-12-05)

**Goal:** every field Calibre shows can be edited in Lorebook, in one
transaction, through a kernel command.

**Command `book.update`** (in `lorebook.library`): arguments `id` and `edit`
(`BookEdit`). `None` leaves a field alone; an empty string or list clears it.
The fields are title, authors, series + index, tags, publisher, languages,
identifiers and comments. Validation runs before any SQL: a blank title, a
negative/non-finite series index, an empty list entry, or a duplicate identifier
scheme is refused with a product message. All writes run inside
`BEGIN IMMEDIATE`, so the optimistic `expectedModified` check and the writes are
one serialised step; a stale token is refused and nothing changes. Authors,
tags, languages and identifiers are replaced as sets, because a partial merge
would leave duplicates Calibre cannot reconcile. `metadata_dirtied` is set on
every successful edit.

**Command `book.set_cover`**: copies a JPEG/PNG/GIF/WebP next to the book as
`cover.<magic-byte extension>`, removes a stale cover in another format, and sets
`books.has_cover = 1`. The image's magic bytes decide the extension. A book that
has not been imported (empty `books.path`) is refused rather than writing into
the library root.

**UI:** the detail pane has an "edit metadata" form with comma-separated lists,
one identifier per line (`scheme: value`), a comments textarea, and a "set
cover" file picker. Read-only libraries hide both actions. A refused stale edit
shows the backend message and keeps the form open.

**Verification:** `cargo test -p lorebook-library-plugin` (9 passing) covers the
round trip, clearing optional fields, an empty title, a stale write, a cover
copy and the read-only open. Mutation: forcing the conflict check off makes
`a_book_edit_round_trips_through_commands_and_refuses_a_stale_write` fail, then
restored. Full suite: 172 passing; clippy clean; `svelte-check` clean; UI build
succeeds.

---

## R1.2 — Embedded metadata and covers (DONE 2026-12-05)

**Goal:** a scanned file carries the metadata and cover inside it, not just its
filename, and a managed import leaves a Calibre-readable cover next to the
book.

**New crate `lorebook-extract`:**

- `Format` (EPUB, MOBI, AZW3, PDF, TXT, CBZ, CBR, DJVU, unknown), `sniff(path)`
  by magic bytes with an extension tie-breaker (TXT has no magic and is
  extension-only), and a `CAPABILITIES` table with `metadata`, `cover`, `read`
  and `write` per format. CBR/DJVU are scan-only; EPUB/PDF/MOBI/AZW3/CBZ/TXT
  are readable; EPUB/CBZ/TXT are writable; MOBI/AZW3/PDF metadata is read-only.
- `ExtractedMetadata` with title, authors, series, series index, tags,
  language, publisher, description, identifiers and an optional cover.
- EPUB: container.xml → OPF, `dc:*`, Calibre `calibre:series` metas and EPUB3
  `belongs-to-collection`, manifest cover (`cover-image`, `meta name=cover`,
  guide fallback). ZIP entries via the `zip` crate, XML via `roxmltree`.
- CBZ: `ComicInfo.xml` (title, series, number, writer, genre, publisher,
  summary, language) and the first image as the cover.
- MOBI/AZW3: PalmDB header, MOBI header, full name, EXTH records (100 author,
  101 publisher, 105 subject, 201 cover offset) and the image record the cover
  offset names.
- PDF: `pdfinfo` for Info fields; `pdftoppm -f 1 -l 1 -singlefile -jpeg` for the
  cover. Missing tools are warnings, not scan failures.
- TXT: format only; the filename parser supplies the metadata.

**Precedence:** embedded field wins when non-empty; the filename parser is the
per-field fallback; the stem is the title of last resort. A scan records the
result and never invents an author. Import writes `cover.jpg` (JPEG) or
`cover.png` into the Calibre book directory and sets `books.has_cover = 1`;
cover failure is reported but does not fail the import.

**Verification:** crate tests build real ZIP/EPUB/CBZ/MOBI fixtures and assert
metadata, cover bytes, sniffing and the capability matrix. Scan tests assert
embedded metadata wins over a wrong filename; import tests assert the cover
lands next to the managed book. Targeted commands:

```
cargo test -p lorebook-extract
cargo test -p lorebook-scan --test scan embedded_metadata
cargo test -p lorebook-scan --test scan cover
```

**Built and measured 2026-12-05.** `lorebook-extract` has 9 tests: EPUB
metadata/cover, EPUB3 `belongs-to-collection`, CBZ `ComicInfo.xml` + first-image
cover, MOBI EXTH + cover, magic-byte sniffing for PDF/CBR/DJVU, TXT's honest
absence of a cover, the capability matrix, and a corrupt ZIP returning an error
rather than panicking. `lorebook-scan` now has 32 integration tests, including
embedded metadata beating a deliberately wrong filename, filename fallback when
the OPF is empty, a managed import writing `cover.jpg` and setting
`has_cover = 1`, and an import without a cover succeeding. Mutation check:
forcing the filename author over the embedded one makes
`embedded_metadata_wins_over_the_filename` fail with
`left: "Wrong Author", right: "Embedded Author"`, then restored. Full suite:
168 passing; clippy clean; `svelte-check` clean; UI build succeeds.

Cover files are written with the extension of the embedded image
(`cover.jpg`, `cover.png`, …), not renamed to JPEG. The extraction crate reports
what the file contains; a conversion to a canonical `cover.jpg` is a separate,
later decision.

---

## R1.1 — Read-only libraries (DONE 2026-12-05)

**Goal:** open a library on a NAS, a borrowed disk or a "look, don't touch"
session without risking a write, and fail clearly if an action tries anyway.

**Implementation:**

- `crates/lorebook-calibre/src/lib.rs` — `open_library_read_only` uses
  `OpenFlags::SQLITE_OPEN_READ_ONLY`, `query_only=ON`, a 5 s `busy_timeout`,
  and still registers `title_sort`/`sortconcat` so `meta` reads. It does not
  call `additive::apply`.
- `Library` gained a `read_only` field, `open_read_only` and `is_read_only`.
  `open_library` and `create_library` also set the busy timeout.
- `lorebook.library` gained `open_with_mode`, `open_read_only` and
  `library.read_only`; `library.open` accepts an optional `read_only`.
- `lorebook.scan` calls `require_writable` in `scan.run`, `scan.resolve`,
  `scan.locate`, `scan.import`, `scan.import_book` and `scan.adopt`; reads
  stay allowed.
- UI: a "read-only" checkbox in the chooser, a badge in the header, and hidden
  scan/import/locate actions.

**Verified:**

```
$ cargo test -p lorebook-calibre --test interop
running 29 tests
...
test result: ok. 29 passed; 0 failed
```

The two new cases prove `PRAGMA query_only = 1`, `busy_timeout = 5000`, that a
`list_books` read still works through `meta`, and that an `INSERT` is refused by
SQLite. Plugin suites: `lorebook-library-plugin` 5/5 and `lorebook-scan-plugin`
8/8; the scan test opens read-only and asserts `scan.run` fails with the
read-only message while `scan.inbox` returns normally.

---

## M1 — Core (Tauri shell, library view)

**Goal:** a running desktop app that opens a Calibre library and lists its books.

**Progress.** M1.1 (Tauri scaffold) and M1.2 (`Library` newtype, pagination,
commands) are done and compiling. M1.3 (SvelteKit UI) and M1.4 (the completion
gate) remain.

One thing M1.2 corrected in the code, not just the plan: `sortconcat` and
`concat` are Calibre **aggregate** functions. They had been registered as
scalars, which SQLite accepts and which silently reports one author for a
three-author book. See `docs/CALIBRE-PROVENANCE.md`.

### M1.1 — Tauri scaffold

Create `src-tauri/` and `ui/`. Do **not** use `create-tauri-app` interactively;
write the files, so the result is reviewable and reproducible.

`src-tauri/Cargo.toml`:
```toml
[package]
name = "lorebook"
version = "0.1.0"
edition = "2021"
rust-version = "1.77"

[lib]
name = "lorebook_lib"
crate-type = ["staticlib", "cdylib", "rlib"]

[build-dependencies]
tauri-build = { version = "2", features = [] }

[dependencies]
tauri = { version = "2", features = [] }
tauri-plugin-dialog = "2"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "1"
tokio = { version = "1", features = ["rt-multi-thread", "macros", "sync"] }
lorebook-core = { path = "../crates/lorebook-core" }
lorebook-calibre = { path = "../crates/lorebook-calibre" }

[features]
custom-protocol = ["tauri/custom-protocol"]
```

Add `src-tauri` to the workspace `members` in the root `Cargo.toml`.

`src-tauri/tauri.conf.json` — window 1200×800, title "Lorebook", devUrl
`http://localhost:5173`, `frontendDist: "../ui/dist"`.

`src-tauri/src/lib.rs` — the app entry, holding library state:
```rust
pub struct AppState {
    /// The open library, or None before one is chosen. Held behind a Mutex
    /// because Tauri commands are async and rusqlite Connection is !Sync.
    library: Mutex<Option<cal::Library>>,
}
```

**Verify:** `cd src-tauri && cargo check` → `Finished` with no errors.
**Note:** Tauri needs `libwebkit2gtk-4.1-dev`. If `pkg-config` cannot find it,
stop and report it — do not substitute a different webkit version.

### M1.2 — Library state and the open/create commands

The existing API is **free functions over `&Connection`**, returning
`Result<T, CalibreError>`:

| Function | Purpose |
|---|---|
| `open_library(&Path) -> Result<Connection>` | open an existing library |
| `create_library(&Path) -> Result<Connection>` | create one Calibre can open |
| `verify_schema(&Connection) -> Result<()>` | assert the schema is one we understand |
| `list_books(&Connection) -> Result<Vec<Book>>` | all books |
| `get_book(&Connection, i64) -> Result<Option<Book>>` | one book |
| `list_sources(&Connection, i64) -> Result<Vec<BookSource>>` | Lorebook's own file sources |
| `list_authors / list_tags / list_identifiers` | reference data |

`open_library` and `create_library` already call `functions::register`; anything
that opens a `Connection` another way must not assume that happened.

**M1.2 must add two things, and they are the real work of this step:**

**1. A `Library` newtype, because rusqlite's `Connection` is `!Sync` and Tauri
requires `Send + Sync` state.** Keep the free functions; the newtype only owns
the connection and the path:

```rust
pub struct Library { conn: Connection, path: PathBuf }

impl Library {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self { conn: open_library(path)?, path: path.to_path_buf() })
    }
    pub fn create(path: &Path) -> Result<Self> {
        Ok(Self { conn: create_library(path)?, path: path.to_path_buf() })
    }
    pub fn conn(&self) -> &Connection { &self.conn }
    pub fn path(&self) -> &Path { &self.path }
}
```

**2. Pagination.** `list_books` returns **every** book. A 50k-book library
serialised into a webview will hang the UI, so the Tauri command must not call
`list_books`. Add:

```rust
/// One page of books. Reads through Calibre's `meta` view — the same view
/// Calibre's own UI reads — so our listing and Calibre's cannot drift.
pub fn list_books_page(conn: &Connection, limit: i64, offset: i64)
    -> Result<Vec<Book>>;

/// Total row count, for the UI's page count.
pub fn count_books(conn: &Connection) -> Result<i64>;
```

`list_books_page` must `SELECT ... FROM meta` with `LIMIT ?1 OFFSET ?2` ordered
by `sort`, because `meta` is a view and hand-joining the same tables is how
listing and Calibre's listing come to disagree.

**Verified trap:** `meta` calls `sortconcat()`, so the view is *only* queryable
once the Calibre SQL functions are registered. A bare `sqlite3` CLI against a
user's library fails with `no such function: sortconcat`. Any tool that reads
`meta` — including a future content server — must register the functions too.
`tests/meta_view.rs` pins this, along with the paging behaviour M1.2 depends
on.

Three Tauri commands, each thin, over a `Mutex<Option<Library>>`:
- `open_library(path: String) -> Result<i64, String>` (returns the book count)
- `create_library(path: String) -> Result<i64, String>`
- `list_books_page(limit: i64, offset: i64) -> Result<Vec<Book>, String>`

**Verify:** `cargo test -p lorebook-calibre` still passes its suite.

### M1.3 — SvelteKit UI: library chooser and book list

`ui/` — Svelte 5 + Vite, static adapter (Tauri serves the built files).

Two views, no router needed yet:
- **Chooser**: "Open library…" and "Create library…" buttons using
  `tauri-plugin-dialog`'s folder picker.
- **Library**: virtualised list of books showing title, authors, formats, and
  the Calibre `#` id. Click a row → detail panel.

State lives in a single `library.svelte.ts` rune holding the open `Library`
handle. Do **not** mirror the whole book list into JS state — call the command
per page. A 50k-book library must not be serialised into the webview.

**Verify:** `cd ui && pnpm check && pnpm build` → both clean.
**Note:** this host uses pnpm with the hoisted linker; build with
`node node_modules/vite/bin/vite.js build`, not `pnpm build`, if the wrapper
misbehaves.

### M1.4 — M1 completion gate

M1 is done when all of these are true. Run them; do not assume.

```sh
# 1. Still green after all the new code
cd /home/alvaro/code-local/rust/lorebook
CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook cargo test
#   expect: 127 passed at HEAD; 0 failed  (117 before the kernel)

# 2. Calibre interop unbroken
CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook \
  bash crates/lorebook-calibre/tests/interop_with_calibre.sh
#   expect: interop: 11 passed, 0 failed

# 3. The app builds
CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook cargo build --release
cd ui && pnpm build
#   expect: both succeed

# 4. A real Calibre library opens in the app  ← the actual M1 deliverable
#   Launch the app, open a library, confirm the book list matches
#   `calibredb list --with-library=<that library>`.
```

**Do not tag M1 complete until check 4 has been done by hand.** A passing test
suite does not prove the app opens a library.

**Status of check 4, 2026-09-26 — partially done, and the remainder is blocked
on the environment, not on the code.**

What was verified: the release binary launches, `main` runs, and the process
stays alive with live `WebKitWebProcess` and `WebKitNetworkProcess` children.
`hyprctl` reports the window as `class: Lorebook`, `mapped: true`,
`visible: true`, `acceptsInput: true`. So the app starts, GTK initialises, and
the webview spawns.

What could not be verified: the window never paints. Screenshots of the
compositor show the desktop behind it, under both the X11 and the Wayland
backend, and `grim` captures of the reported window geometry contain other
applications' pixels. The window is created and mapped but its surface stays
blank.

That is a WebKitGTK-rendering-under-Hyprland symptom, not evidence about this
app: the frontend builds, `svelte-check` is clean, and the same library opens and
lists correctly through the core API. What is genuinely unproven is the last hop
— that the webview loads `index.html` and the IPC round trip works — because that
requires a painted window to observe.

**To close this: run the app on a session where WebKitGTK paints, and confirm a
library opens and lists.** Until then M1 is not tagged complete.

Commit: `feat(m1): Tauri shell, library open/create, book list view`
Tag: `v0.1.0-m1-core` (move the existing `v0.1.0-calibre-interop` — it marks the
backend half, which is a useful historical marker; do not delete it).

---

## M2 — Storage model (spec §3)

**Goal:** `book_sources` populated by scanning a directory, with managed /
reference / symlink kinds and incremental re-scan.

This is where the app stops being a Calibre viewer and starts being the tool the
spec describes. It is also where the "no silent adoption" rule (§3.3) lives, and
it is the first milestone where a bug can *destroy a user's files*. Read §3
before writing any of it.

### M2.1 — Content hashing and identity

The merge key is the content hash, not the path (spec §3.4). A book's identity
is its bytes.

Add to `lorebook-core`: `ContentHasher` — BLAKE3 (faster than SHA-256 and
Calibre does not care which digest is used, since the hash lives in *our* table).

```
crates/lorebook-core/src/hash.rs
  pub struct ContentHasher;
  pub fn hash_file(path: &Path) -> Result<String>;   // hex, streaming, 1MiB buffer
```

**Verify:** a unit test that hashes a known file and asserts the exact hex
value, plus a test that the same content at two paths yields one hash.

### M2.2 — The scanner

```
crates/lorebook-scan/src/lib.rs
  pub struct ScanRoot { pub id: i64, pub path: PathBuf, pub recursive: bool }
  pub struct ScanOptions { pub formats: Vec<String>, pub follow_symlinks: bool }
  pub struct ScanReport { pub added: usize, pub updated: usize,
                          pub missing: usize, pub errors: Vec<(PathBuf, String)> }
  pub fn scan(conn: &Connection, root: &ScanRoot, opts: &ScanOptions)
             -> Result<ScanReport>;
```

Rules, each with a test:
- A file whose content hash already exists adds **no** book — it becomes a
  `book_sources` row pointing at the existing book (spec §3.4).
- A file already recorded is not re-hashed if size and mtime match
  `book_sources` (this is what makes re-scan cheap).
- A `book_sources` row whose file has vanished is set to `state = 'missing'`,
  **never deleted** — the user's file might be on an unmounted drive.
- Symlinks are recorded as `kind = 'symlink'`, never followed silently; the
  report lists what was skipped.

**Verify:** a test fixture directory of 5 files scanned twice — the second scan
reports 0 added and 0 updated, and every `book_sources` row is unchanged.

### M2.3 — Never silently adopt (§3.3)

A referenced file is never copied or adopted without an explicit user action.
Enforce it in the type system, not in review: the scan API returns
`reference` rows only, and the only function that creates a `managed` row is
`adopt_source`, which requires an explicit call and is not reachable from scan.

**Verify:** a test asserting no code path from `scan` produces `kind='managed'`.

### M2.4 — M2 completion gate

M2 is done when all of these are true. Run them; do not assume.

```sh
cd /home/alvaro/code-local/rust/lorebook
export CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook

# 1. The whole workspace is green
cargo test --workspace
#   expect: 127 passed at HEAD; 0 failed  (85 passed at M2)

# 2. Extending the library has not broken Calibre reading it.
#    This is the check that matters most: M2 writes to book_sources and to
#    books/data, and a mistake there shows up as Calibre refusing the file,
#    not as a failing Rust test.
bash crates/lorebook-calibre/tests/interop_with_calibre.sh
#   expect: interop: 11 passed, 0 failed

# 3. No lint debt
cargo clippy --workspace --all-targets
#   expect: no output

# 4. The app still builds
cargo build --release
#   expect: Finished `release` profile
```

**Status, 2026-09-28: all four pass.** 85 tests (60 at M1, plus 8 for the
hasher and 17 for the scanner), interop 11/11, clippy clean, release builds.

**Not required for M2, and not done:** the scan is not exposed over IPC to the
UI yet, so there is no way to point the app at a folder from the interface. That
is a UI milestone, not a storage one. A scanned book's title is its filename stem
until M3 parses real metadata — deliberately, because inventing metadata during
a scan is how a library ends up with plausible wrong titles.

**One bug M2's own tests found, recorded because it is the kind that ships.** The
new-book path originally hardcoded `kind='reference'`, so a symlink that was the
first sighting of its content was recorded as a file the app believed it owned —
and `SourceKind::owns_file` is exactly the predicate that authorises deleting it.
A scan could therefore mark a user's own file as ours to delete. Both paths now
derive the kind from the `SourceKind` enum rather than a string literal, and a
test links to content *outside* the scan root so it actually reaches that code.

Commit: `M2.1` then `M2.2 + M2.3`
Tag: `v0.2.0-m2-storage-model`

---

## M3 — Curation pipeline (spec §3.6)

**Goal:** identify, resolve, enrich, deduplicate, classify. Inbox view.

**Status:** M3.1 (filename parser), M3.2 (dedupe decisions) and M3.3 (inbox and
transactional merge) are built. The pipeline **wire** is R0 in
`docs/ROADMAP.md`; enrich/classify are not built. The paragraph below explains
why this milestone is still the right foundation, not a claim that it is
complete.

**The largest and most valuable milestone.** A library view built before this has
unstable identities and no metadata worth filtering by, and has to be rebuilt
rather than restyled. Do not reorder it earlier.

### M3.1 — Filename parsers — **DONE 2026-09-29**

Port Calibre's `FileInfo` regex set rather than writing new patterns. The
patterns live in Calibre's source; extract them the same way
`tools/extract_schema.py` extracts the schema, so a Calibre upgrade surfaces a
diff instead of a silent behaviour change.

Built at `171a07a`: `crates/lorebook-parse/src/lib.rs` and a 33-case table in
`crates/lorebook-parse/tests/parse.rs`, including Calibre's own save format.

```
crates/lorebook-parse/src/lib.rs
  pub struct ParsedName { pub title: String, pub author: Option<String>,
                          pub series: Option<String>, pub series_index: Option<f64>,
                          pub index: Option<u32>, pub pubdate: Option<String>,
                          pub tags: Vec<String> }
  pub fn parse(name: &str) -> ParsedName;
```

**Verify:** `cargo test -p lorebook-parse` → the 33-case table passes.

**Not wired:** `lorebook-scan` has the dependency, but `record_file` still
titles a new book from its file stem. R0 calls `parse()` and constructs
`ScannedEntry` from it.

### M3.2 — Deduplicate with version awareness

The rule from §3.6: same work, different version → one book with many sources.
Same work, same version, different files → **propose**, never merge silently.

Confidence thresholds from the spec, and a test per threshold at the boundary
(0.499 / 0.500 / 0.501) asserting the bucket, because off-by-one here silently
merges or splits a user's library.

### M3.3 — Inbox — **DONE 2026-09-30**

Every uncertain decision lands in `inbox_items` with its evidence. The user
resolves; the app never guesses destructively.

Built: `crates/lorebook-scan/src/{inbox,resolve}.rs`, additive tables in
`lorebook-calibre/src/additive.sql`. Merge is a transaction, so a refusal
leaves the library untouched. Three answers per pair, and `defer` is a true
no-op.

**Verify, and what it actually found.** `cargo test --workspace` → **117
passed, 0 failed**; clippy clean; the 11-check real-Calibre interop suite
passes. The two tests that were red when this milestone was picked up were
red *for the wrong reason* — they blamed the merge path for refusing to merge
a book with no file behind it, and the refusal was correct. Their real defect
was an assumption about the Calibre fixture, and fixing it exposed a production
bug underneath: `calibre_schema.sql` omitted the `annotations` table that
Calibre's own `books_delete_trg` deletes from, so **every book deletion on a
library we create failed** — and a merge is a book deletion. This milestone
could never have completed a merge on a real library.

Two new test files, both mutation-proven (three mutations each, all killing the
suite): `crates/lorebook-calibre/tests/schema_completeness.rs`, and
`resolve.rs::a_merge_works_against_a_library_calibre_itself_wrote`. They prove
different things and only the pair is complete — the fixture-based one cannot
catch our schema omitting a table, because the fixture supplies it, and the
schema-based one names no fixture.

`PairAction::from_str` is now the `FromStr` trait returning
`Result<Self, UnknownPairAction>`, so an unknown stored action is reportable
rather than collapsing into "unresolved".

**Still open in M3:** the wire, not the parser. M3.1 is built (2026-09-29),
M3.2 and M3.3 are built, but the end-to-end check — scan a real directory, watch
a pair land in the inbox, accept it — runs against `library_with_books`, a
constructed library, not a scanned directory on disk. R0 closes this.

**Correction, 2026-11-06: the missing E2E is not a missing TEST, it is a missing
WIRE, and M3.1 was why.** Measured by grep, not memory:

- `dedupe_decision` and the `ScannedEntry` it takes are constructed **nowhere in
  the application**: `ScannedEntry {` appears only inside `dedup.rs`' own unit
  tests.
- `propose_pair` is called **only from `resolve.rs` its own tests**.
- `lib.rs` mentions `inbox` exactly once — the `pub mod` line. `scan()` writes
  `books` and `book_sources` and nothing else.

The parser now exists, so the original blocker is gone; the wire is still
missing. There is no code path from a file on disk to an inbox pair, and the E2E
cannot be written honestly until there is one. `lorebook-scan` depends on
`lorebook-parse`, but `record_file` still titles a new book from its file stem.
R0's first task is to call `parse()`, build `ScannedEntry`, and call
`dedupe_decision` and `propose_pair` from the scan path; then the E2E is a
half-hour of work rather than a redesign.

---

## M4–M6 — Search, templates, columns

**Roadmap mapping:** these are **R2** in `docs/ROADMAP.md`, after R1's general
library surface (embedded metadata, book editor, bulk edit, all column types,
metadata providers, multiple/read-only libraries, packaging).

Ordering is forced (spec §10): **the template language (M5) before composite
columns (M6)**, because §5.1's default column set contains composite columns.
Build M6 first and the app opens with a broken library view.

- **M4** — port Calibre's search parser, compile to SQL, FTS5 index. Port, do
  not reinvent: Calibre's search language is a user-facing compatibility
  surface, and a subtly different grammar is worse than none.
- **M5** — template language with a **fixed** function registry. `#length` and
  `#read_dates` must work verbatim. An unknown function must produce a visible
  error in the cell, never a silent empty string — a silently empty column is
  indistinguishable from a book with no data.
- **M6** — the full §5.1 default column set, column editor, tag browser, column
  colouring, virtual libraries.

---

## M7–M14 — deferred, not scheduled

**Roadmap mapping:** M7/M8/M10 → **R5**; M9/M12 → optional / **R6**, not core;
M11/M14 → **R6**; M13 → **R4**. The 2026-11-23 "M1 only" scope is superseded by
`docs/ROADMAP.md`; these rows are ordering constraints, not a commitment.
R1's extraction/editor/providers, R3's command/config surface and R4's server
are new work not present in the M1-M14 table.

Listed with their ordering constraints. Detail belongs in a per-milestone
section written *before* that milestone starts — not now, because writing it now
means writing it from imagination.

| M | Ships | Must come after |
|---|---|---|
| M7 | WASM plugin host, capability grants, event bus | M5 (plugins use the template language) |
| M8 | Built-in plugins: Count Pages, Metadata Backfill, Filename Parser, Action Chains, EpubMerge/Split | **M7** — they are plugins precisely to exercise the same API path a third party will. A plugin API only the app uses is an API nobody has tested. |
| M9 | Instance sync (`lore_metadata`), "instance suggests" per-field | M3 (no signals without the pipeline) |
| M10 | Action chains as an event pipeline, run log | M7, M8 |
| M11 | `reading_state` + `#read_progress` | M5 |
| M12 | Tiered analytics + separate exchange consent | M9 |
| M13 | Read-only OPDS, localhost-bound; no Calibre sync protocol | M9, M11 |
| M14 | EPUB/AZW3/MOBI readers and writers | M2 |

**M7 is the gating decision for M8.** Do not build the built-in plugins first
"because they're easier" — the spec's reason for making them plugins is the
reason they must come second.

---

## Standing rules for every implementer

These are not style preferences. Violating them breaks something a user cares
about.

1. **Never modify an already-applied migration.** Write a new one. This applies
   to `additive.sql` too, now that it has shipped in a tagged commit.
2. **Never `ALTER` a Calibre-owned table.** If Lorebook needs a field Calibre
   does not have, it goes in an additive table.
3. **Register Calibre's SQL functions before any write.** Skipping this fails
   with `no such function: title_sort` at the *insert*, which reads like a
   schema bug and is not.
4. **Never let Calibre compute something twice.** `sort` and `uuid` are Calibre's
   via trigger. Writing them yourself is redundant at best and divergent at
   worst.
5. **Destructive operations require an explicit user action and a preview.**
   Scan, curate and classify never delete a file and never delete a book row.
   `state = 'missing'` is the mechanism for absence, not deletion.
6. **An unknown template function renders a visible error**, never an empty
   string.
7. **Verify with the command stated.** Each task gives an exact command and its
   expected output. If the output differs, stop.
8. **Commit at every task boundary**, explicit paths only in a repo that may
   have another agent in it. `git add -A` in such a repo absorbs someone else's
   work-in-progress into your commit.
9. **Every user action is a command.** The UI, keymap, command palette, CLI and
   plugins call the same registered command with the same validation. An action
   that exists only as a button handler is not a feature of a configurable app.
10. **Configuration is data.** A default is a preset, not a branch in Rust. A
    setting that cannot be exported, imported and tested is not a setting.

## Adding a milestone's detail section

When a milestone is next to start, add its section to this file *before* writing
code, with the same shape as M1 and M2: goal, exact files, complete code, a
verification command with expected output per step, a completion gate, and the
commit/tag to use. The plan is a living document; a milestone whose plan is
written after the code is a milestone whose design was settled by accident.

## R3.4 — CLI, first slice (PARTIAL 2026-12-05)

`crates/lorebook-cli` installs a `lorebook` binary with four commands:
`query` (the same compiler the UI uses), `scan`, `import` and `export`.
Every command opens a library and calls the shared crate functions — no second
query engine, no second import path. Errors exit non-zero, so a typo in a query
is a failure rather than an empty table.

**Proof:** `cargo test -p lorebook-cli` → 2 passed (scan/query/import/export
round trip, bad search fails); workspace 215 passed, clippy clean. Mutation:
disabling the numeric validation makes `rating:not-a-number` exit zero and the
test fails; restored.

**Still open:** profiles/`--profile`, a `config` command, `--format json|csv`
for more than export, and shell completions.

## R3.3 — Profiles (PARTIAL 2026-12-05)

`lorebook-profile` loads two TOML files — `$XDG_CONFIG_HOME/lorebook/profile.toml`
and `<library>/.lorebook/profile.toml` — with fixed precedence: later scalar
wins, `[keys]` merges key-by-key, `[[views]]` merges by name. Unknown sections
are preserved so a plugin can own one. `profile.load`/`profile.export` are
kernel commands and the UI shows the merged theme/density, named views as
search chips, and the keymap.

**Proof:** `cargo test -p lorebook-profile` → 5 passed (precedence, library-only,
malformed TOML names the file, export reload, conventional path);
`cargo test -p lorebook-library-plugin --test library a_library_profile` → 1
passed; workspace 221 passed, clippy clean, svelte-check 0/0, UI build ok.
Mutation: pushing duplicate views instead of merging by name fails the
precedence test; restored.

**Superseded:** keydown execution and key chords are R3.2b; view apply/editing
is R3.3b. **Still open:** per-view pane layout and a full profile editor.

Profiles are TOML documents merged global → user → library; keymaps and view
layouts are data in a profile, never compiled conditionals. Implementation
starts with the loader and its precedence test, then the palette consuming the
same command metadata.

## R3.2 — Command palette and keymap dispatch (PARTIAL 2026-12-05)

Ctrl/Cmd+K opens a palette fed by `kernel_commands` (`core.commands`), so a
plugin's command appears with no frontend list to update. Selecting a command
builds one field per `CommandSpec.args` entry, parses JSON where possible, and
invokes through `kernel_invoke`. Single-key bindings from the merged profile
call the same registry; Escape closes the palette and form fields never consume
a binding.

**Proof:** `npx svelte-check` → 0 errors, 0 warnings; `npm run build` → ok.
The palette cannot be exercised in a Tauri window on this host (WebKitGTK paints
nothing under Hyprland, M1.4), so this is build-verified, not click-verified.

**Superseded:** multi-key sequences (`g g`) and chord timeouts are R3.2b.
**Still open:** keymap conflict detection and palette fuzzy scoring.

## R4.1 — Read-only OPDS server (PARTIAL 2026-12-05)

`lorebook-opds` is an Axum service over the same read-only database the desktop
app opens. `/opds` is a navigation feed, `/opds/all` and `/opds/search` are
paged acquisition feeds (50/page), and `/opds/books/{id}/download/{format}`
streams a file with its real MIME type. Every request needs a per-device key,
as HTTP Basic or `?key=`; no devices means no routes. Only canonical paths
inside the library root are served, so a `reference` file outside the library
is deliberately not exposed.

`lorebook --library DIR serve --addr 127.0.0.1:8080 --device phone:KEY` starts
it; the command refuses to start with no key.

**Proof:** `cargo test -p lorebook-opds` → 3 passed (401/Basic/feed/download/
search, wrong key and unknown format, path containment); `cargo test -p
lorebook-cli serve_starts` starts the real binary and reads `/opds?key=` over
TCP. Workspace 225 passed, clippy clean. Mutation returns `true` from
`authorized`: the 401 assertion fails; restored.

**Still open:** OPDS by-author/by-tag navigation and acquisition thumbnails.
Calibre sync is not an open feature: Calibre has no documented two-way desktop
sync protocol, so OPDS is the deliberate interoperability boundary.

## R4.2 — Calibre sync boundary (DECIDED — OPDS ONLY, 2026-12-05)

Calibre exposes OPDS and a content server, not a documented two-way desktop
sync protocol (`calibredb --help | grep -ci sync` returns 0). The earlier
`/last_read_positions` plan is superseded. Lorebook serves read-only OPDS and
does not invent a Calibre-compatible position wire. A future Lorebook sync
protocol would be a separately named product surface, never a compatibility
claim.

## R5.1 — Built-in tools as a plugin (PARTIAL 2026-12-05)

`lorebook-builtins` is loaded like any other plugin and registers
`builtin.count_pages` (EPUB spine items, CBZ page images, PDF via poppler,
optional write to a custom column) and `builtin.filename_metadata` (literal
pattern with `{author}`/`{title}`/`{series}`/`{series_index}` placeholders).
Both go through `LibraryService`; neither opens SQLite itself. `page_count`
lives in `lorebook-extract` and refuses formats it cannot paginate instead of
guessing.

**Proof:** `cargo test -p lorebook-extract page_counts` → 1 passed;
`cargo test -p lorebook-builtins` → 2 passed (pattern parse, 3-page EPUB written
into a `pages` int column); workspace 228 passed, clippy clean. Mutation
multiplies the spine count by zero and the stored value assertion fails;
restored.

**Superseded:** Metadata Backfill is R5.5 and EPUB merge/split is R5.3; both are
done. **Still open:** plugin-level undo for these writes.

## R6.1 — Reading progress and an EPUB reader (DONE 2026-12-05)

`reading_state` (already additive) now has `get_reading_state` /
`set_reading_state`: one row per book+format+device, validated fraction, upsert,
and a database CHECK as the second line of defence. `reading.get`/`reading.set`
are kernel commands.

`epub_chapters` reads the spine in order, resolves each manifest href through
the same normaliser as covers, and returns the XHTML plus a title. `book.chapters`
is a command; the reader modal shows a sandboxed iframe (`sandbox=""`, no
scripts), restores the saved fraction for a per-install device id, and writes
the fraction when the chapter changes.

**Proof:** `cargo test -p lorebook-calibre --test reading` → 1 passed;
`cargo test -p lorebook-library-plugin --test library reading_positions` → 1
passed; `cargo test -p lorebook-extract epub_chapters` → 1 passed; extension
of the builtins test asserts `book.chapters` returns 3 spine documents.
Workspace 231 passed, clippy clean, svelte-check 0/0, UI build ok. Mutation
removes the `ON CONFLICT` clause and the "two devices, then update" assertion
fails; restored.

**Image assets (2026-12-05).** A chapter's relative `<img src="...">` targets
are read from the same ZIP and replaced with `data:<mime>;base64,...`, so an
illustration or a cover-only page survives the sandboxed iframe. Absolute,
`data:` and fragment URLs are left alone; CSS `url()` and `@import` are still
not rewritten.

**Proof:** `cargo test -p lorebook-extract epub_chapters` → 1 passed: the
fixture chapter contains `<img src="images/cover.jpg">` and the returned HTML
contains `data:image/jpeg;base64,`. Workspace 256 passed, clippy clean.
Mutation makes `is_relative_image` false and the inlining assertion fails.

**Chapter-start CFI (2026-12-05).** `reading.set` accepts `chapter` (0-based).
When no explicit `cfi` is given it stores `epubcfi(/6/{2*(chapter+1)}!/4)`,
a valid EPUB locator for the start of that spine item; the fraction remains
the fallback for formats without one. The reader restores from the CFI first
and only uses `posFrac` when the locator is absent or unparseable.

**Proof:** `cargo test -p lorebook-library-plugin reading_positions` → 1
passed: writing chapter 2 with no `cfi` reads back
`epubcfi(/6/6!/4)`. Workspace 258 passed, clippy clean, svelte-check 0/0, UI
build ok. Mutation drops the chapter-to-CFI fallback and the assertion fails
(`left: "" right: "epubcfi(/6/6!/4)"`); restored.

**Progress in the book list (2026-12-05).** `reading.list {book_ids, device}`
returns the latest position per requested book for one device (newest `epoch`
wins, capped at the page limit). The book-list title cell shows a small bar for
any book with a saved position, refreshed whenever the visible page changes.
Progress is decoration: a failed lookup or an older library without the
additive table still lists books.

**Proof:** `cargo test -p lorebook-calibre --test reading` → 2 passed: two
formats for one book collapse to the newer state and a phone position is not
mixed into the laptop result. `cargo test -p lorebook-library-plugin
reading_positions` exercises `reading.list` through the command registry.
Workspace 259 passed, clippy clean, svelte-check 0/0, UI build ok. Mutation
removes the per-book dedupe and the list has 3 rows instead of 2; restored.

**Reader stylesheets (2026-12-05).** `reader_chapters` inlines every manifest
`text/css` item into each chapter's `<head>`, after stripping `@import` and
replacing every `url(...)` target with `none`. Typography, spacing and colours
survive; a book cannot make the sandboxed reader fetch from the network. The
text-extraction path (`epub_chapters`, used by `book_text`) deliberately stays
unstyled so CSS never enters the full-text index.

**Proof:** `cargo test -p lorebook-extract epub_chapters` → 1 passed: the
fixture CSS contains `color: #123456`, an `@import` and a remote `url()`, and
the reader HTML has the colour but neither remote token, while
`epub_chapters` still has no `<style>`. Workspace 259 passed, clippy clean.

**AZW3/MOBI reading (2026-12-05).** `book.chapters` still prefers an EPUB
source. When the book has none but has a usable MOBI or AZW3, it runs Calibre's
`ebook-convert` into a temporary EPUB and feeds that through the same reader,
so there is no second PalmDB chapter parser to maintain. The temporary file is
deleted when the call returns; a missing converter or a failed conversion is a
clear `Unsupported` error, not an empty reader.

**Proof:** `cargo test -p lorebook-builtins azw3_books_read` → 1 passed: the
test builds a three-chapter EPUB, converts it to AZW3 with `ebook-convert`,
imports the AZW3 in reference mode, and `book.chapters` returns HTML containing
the original chapter text. Workspace 264 passed, clippy clean, svelte-check 0/0,
UI build ok. Mutation disables the MOBI/AZW3 selection and the command returns
`book has no readable EPUB, MOBI or AZW3`; restored.
Mutation skips `inject_css` and the `<style>` assertion fails; restored.

**Text-level CFI (2026-12-05).** `ui/src/lib/cfi.ts` encodes and decodes the
subset of EPUB CFI needed for a text position: `/6/{itemref}` selects the spine
item, `!/4` enters the body, odd/even steps walk to a text node, and `:offset`
is a character offset in that node. The reader finds the first visible text at
the iframe's top (`caretRangeFromPoint`, then a text-node walk), builds the path
from the DOM, and saves it after a 600 ms scroll pause. On load it walks the
same path, places a collapsed range at the offset and scrolls that range to the
top; malformed or chapter-start CFIs fall back to the chapter start. The iframe
keeps scripts blocked under `sandbox="allow-same-origin"`, which only lets the
parent read the document.

**Proof:** `node --test tests/cfi.test.ts tests/ui-text.test.ts` → 4 passed
(CFI round-trip, chapter start, malformed input, and no literal `\uXXXX`
escapes in Svelte markup); dropping the final-odd-step guard fails the
malformed case (`{chapter: 2, steps: [2], offset: 4}` instead of null), and
writing `save to disk\u2026` into the markup fails the text guard; workspace 283
passed, clippy clean, svelte-check 0/0, UI build ok. The click-through remains
under the WebKitGTK gate.

## R6.3 — Metadata exchange (DONE 2026-12-05)

`lorebook export` writes `[{book, metadata}]` and `lorebook apply-metadata FILE`
reads the same shape back, carrying `expectedModified` so an edited book is
refused rather than overwritten. It is a file exchange, not a network service;
the CLI tests prove the round trip.

**Proof:** `cargo test -p lorebook-cli metadata_export` → 1 passed (export,
out-of-band title change, apply restores it). Workspace 240 passed, clippy
clean. Mutation iterates zero items and the restored title assertion fails.
Network exchange is out by scope; the file round trip is the whole feature.

## R6.2 — Conversion export (DONE 2026-12-05)

`builtin.convert` runs the installed `ebook-convert` from the first usable
source to an explicit output path. The target format is a closed allowlist
(`epub`, `mobi`, `azw3`, `pdf`, `txt`, `docx`, `htmlz`), and failure carries the
tool's stderr. It exports; it deliberately does not add the result as a book
format, because that write belongs to the import pipeline.

**Proof:** `cargo test -p lorebook-builtins conversion` → 1 passed (EPUB → TXT
contains the chapter text; an `exe` target is refused). Workspace 232 passed,
clippy clean. Mutation reports `bytes: 0` and the non-empty assertion fails;
restored.

## R6.4 — Send-to-device (DONE 2026-12-05)

The selection bar gains `send to device…`: a directory picker, then
`builtin.save_to_disk {books, template: "", dest}`. An empty rendered template
is the one deliberate exception to `safe_relative`'s non-empty rule — it means
"copy to the destination root" — while every non-empty template still refuses
`.` and `..`. This is a filesystem transport for a mounted e-reader; it is not
a device driver and does not invent an MTP protocol. OPDS remains the network
path.

**Proof:** `cargo test -p lorebook-builtins save_to_disk_renders` → 1 passed,
now also asserting that the empty template puts the file directly in `device/`
and not under an author/title directory. Removing the empty-template branch
fails with `InvalidArgs("template rendered an empty path")`; restored. Workspace
283 passed, clippy clean, svelte-check 0/0, UI build ok.

## R5.2 — General undo/redo (PARTIAL 2026-12-05)

Every `LibraryService::with_library` call runs under a SQLite session. A
non-empty changeset means the call wrote, and the bytes go onto an in-memory
undo stack (redo is cleared). `history.undo` pops, inverts the changeset and
applies it; `history.redo` replays the original. Opening, creating or closing a
library clears both stacks. The rule is data-driven: no per-command list of
"undoable" methods to forget. `history.status` reports depth, and Ctrl/Cmd+Z /
Shift+Ctrl/Cmd+Z are wired in the UI.

**Proof:** `cargo test -p lorebook-library-plugin --test library undo_reverts`
→ 1 passed (title After → undo Before → redo After, then both return false).
Workspace 233 passed, clippy clean, svelte-check 0/0, UI build ok. Mutation
applies the original changeset instead of inverting it and the first undo
assertion fails; restored.

**Still open:** persisting history across restarts, per-command labels in the
history, and action chains/macros on top of this.

## R5.3 — Command chains and macros (PARTIAL 2026-12-05)

`chain.run` executes a JSON array of `{command,args}` steps in order and stops
at the first failure, naming the step. `chain.save/list/delete/run_saved` store
named chains in the additive `command_chains` table; a saved chain is the macro
feature. A chain cannot call another chain, so recursion is refused at parse
time rather than bounded at runtime.

**Proof:** `cargo test -p lorebook-library-plugin --test library chains_run` →
1 passed (two book updates, save/list/run/delete, a failing step names step 2,
nested chain refused). Workspace 234 passed, clippy clean. Mutation ignores a
step error and the failing-step assertion breaks; restored.

**Chain editor (2026-12-05).** The library screen has a chains panel that lists
saved chains (run/edit/delete), edits their steps as `{command,args}` rows, and
saves through `chain.save`, so the editor and the CLI share one command. A
malformed JSON argument is refused before the command is called.

**Proof:** svelte-check 0/0 and the UI production build pass; no Rust changed,
so the existing 256-test workspace still applies. The panel uses the same
`chain.list/save/delete/run_saved` commands the kernel test covers.

**Still open:** parameterised macros and per-step undo grouping (each write is
currently its own history entry).

## R5.4 — WASM plugin host (DONE 2026-12-05; trust policy open)

`lorebook-wasm` loads `<id>.wasm` with a sibling `<id>.toml` manifest. The
manifest's capabilities gate the host imports; `commands.register` is the only
one granted in this slice, and a module without it is refused before
instantiation. Commands must live under the plugin's own id namespace. Each
invocation gets a fresh store and 5,000,000 fuel, so an infinite loop fails
instead of hanging the app; the ABI returns `[u32 length][UTF-8 JSON]`.

The desktop app scans `$XDG_DATA_HOME/lorebook/plugins` (fallback
`~/.local/share/lorebook/plugins`) at startup; a broken plugin is logged and
skipped, never fatal.

**Proof:** `cargo test -p lorebook-wasm` → 5 passed (register/run, missing
capability, foreign namespace, fuel exhaustion, malformed module). Workspace
239 passed, clippy clean. Mutation disables the capability check and the
missing-capability test fails; restored.

**Event bus (2026-12-05):** `events.emit` is the second grantable capability.
The host import validates an event name and JSON payload, queues it, and the
host publishes it on the kernel bus after the command returns. A module
without the grant can import `emit` (the ABI stays link-compatible) but every
call returns -1 and no event reaches the bus.

**Proof:** `cargo test -p lorebook-wasm a_plugin_with_events` → 1 passed: a
granted plugin delivers `{"n":1}`; the same module without `events.emit`
delivers nothing. Workspace 247 passed, clippy clean. Mutation removes the
runtime capability check and the denial assertion fails.

**Persistent state (2026-12-05):** `state.persist` is a third grantable
capability. `state_set(key, value)` is bounded (256-byte key, 64 KiB value);
`state_get(key, out, cap)` writes `[u32 length][UTF-8 value]` and returns -1
for a missing key or -2 for a short buffer. The map is loaded from the
plugin's sibling `*.state.json` before each invocation and written back after
it, so a plugin can keep a counter across commands and across a reload. A
module without the grant still links but every call returns -1.

**Proof:** `cargo test -p lorebook-wasm plugin_state` → 1 passed: `demo.set`
writes `"1"`, the plugin is dropped, a fresh `demo.get` plugin reads `"1"` from
the same file. Workspace 253 passed, clippy clean. Mutation makes `load_state`
return an empty map and the reload assertion fails.

**Settings catalog (2026-12-05).** `CatalogPlugin` registers `plugins.list`,
which scans the plugin directory, parses every `*.toml` manifest and reports
whether the sibling `.wasm` exists and whether the kernel has it active.
Malformed manifests are returned under `errors` instead of disappearing. The
desktop loads the catalog before the plugin modules, and the header's `plugins`
panel shows id, name, version, capabilities, path, module presence and active
state, with install-bundled, reload and uninstall actions. The install path
writes `<id>.toml` and `<id>.wasm` atomically, loads the module, and removes the
files if loading fails. Uninstall unloads before deleting and keeps state unless
asked to purge it. The scan does not instantiate modules, so a module that fails
to load is still visible.
Proof: `cargo test -p lorebook-wasm --test wasm` -> 14 passed, including
install/reload/uninstall and invalid-id refusal; `cargo test -p lorebook-wasm
--test bundled` -> 3 passed (all ten artifacts, commands, capability denial);
workspace 320 passed, clippy clean, svelte-check 0/0, UI build ok.

**Command invocation (2026-12-05).** `commands.call:<pattern>` lets a module
invoke another kernel command through the `invoke` import. The grant is scoped:
`core.ping` matches exactly, `core.*` matches a prefix, and a module without a
matching capability gets -1 and no result. The host writes
`[u32 length][UTF-8 JSON]` into the module's output buffer and returns -7 when
it is short. The grant is intentionally not a blanket `commands.call`, because
the kernel's ordinary `invoke` bypasses per-caller permissions; a wildcard is
still possible and should be paired with a trusted manifest.

**Proof:** `cargo test -p lorebook-wasm commands_call` → 3 passed (granted
call returns `core.ping`'s `{"pong":true}`; missing grant returns null; a
`commands.call:other.*` grant does not match `core.ping`). Workspace 283
passed, clippy clean. Mutation makes `call_pattern_matches` accept everything
and the scoped test fails; restored.

**Still open:** a file/network capability set (none is granted today),
signing/untrusted-plugin policy, and a pinned-artifact provenance check. A
settings panel exists; granting capabilities from it does not. CI rebuilds and
exercises the ten artifacts, but it cannot byte-compare wasm from different
runners without a pinned container or checksum manifest.

## R5.3 — EPUB merge and split (DONE 2026-12-05)

`builtin.epub_split {book, out_dir}` writes one standards-shaped EPUB per
spine document (`book-{id}-{NNN}.epub`). `builtin.epub_merge {books, out,
title?}` concatenates the spine documents of several books into one EPUB with
a fresh OPF, manifest and spine. Both reuse `lorebook_extract::epub_chapters`
for the reading order and never touch the source files.

**Proof:** `cargo test -p lorebook-builtins epub_split` → 1 passed: split
yields 3 files each with exactly 1 chapter, merge of two 3-chapter books
yields 6 readable chapters. Workspace 241 passed, clippy clean. Mutation
writes every chapter into every split file and the 1-chapter assertion fails.

**Still open:** EPUB metadata merge policy (title/series/identifiers), cover
selection, and splitting by a selected chapter range rather than one-per-file.

## R5.5 — Metadata backfill (DONE 2026-12-05)

`metadata.backfill {provider, books, apply?}` asks the provider for
`"{title} {first author}"`, takes the first suggestion, and builds an edit that
only fills blanks: authors and tags only when the book has none, languages
only when empty, and an ISBN identifier only when no ISBN scheme exists. The
edit carries `expectedModified`. Without `apply: true` it returns the plan
without writing.

`LibraryPlugin::with_providers_json` injects a registry for tests;
`LOREBOOK_PROVIDERS_JSON` does the same for a user without a rebuilt binary.

**Proof:** `cargo test -p lorebook-library-plugin metadata_backfill` → 1
passed against a local fixture HTTP server: authors, tags, languages and ISBN
are filled; a second run plans no fields. Workspace 242 passed, clippy clean.
Mutation hides `authors` from the reported fields and the test fails.

**Still open:** choosing among multiple suggestions, cover download, and
per-provider field preferences.

## R2.2b — Book-text FTS (PARTIAL 2026-12-05)

`book_text_fts` is a second FTS5 table (`book UNINDEXED, text`), created
additively like `book_fts`. `lorebook_extract::book_text` reads EPUB spine
documents (via `epub_chapters` + `plain_text`), PDF through `pdftotext`, and
TXT directly; other containers are refused rather than indexed empty.
`fts.index_text {book}` extracts outside the library lock and replaces one
row; `fts.text_search` returns the same `{hits, total}` shape as `fts.search`;
`fts.text_status` counts indexed books. The UI adds a "book text" search mode
and an "index text" action per book.

**Proof:** `cargo test -p lorebook-extract plain_text` → 1 passed;
`cargo test -p lorebook-library-plugin book_text` → 1 passed (index a TXT,
search "spice", snippet has `[spice]`, status 1/1). Workspace 244 passed,
clippy clean, svelte-check 0/0. Mutation skips the insert and the text search
finds zero hits.

**Still open:** EPUB asset extraction and PDF text-layout quality.

## R2.3b — Save to disk (PARTIAL 2026-12-05)

`builtin.save_to_disk {books, template, dest}` renders the fixed-registry
template against `{title, authors, author_sort, series, series_index, id,
formats}`, sanitises each path component, refuses `.`/`..`/backslashes, and
copies every usable source under the rendered directory with its original
filename.

**Proof:** `cargo test -p lorebook-builtins save_to_disk` → 1 passed: one EPUB
lands under `<dest>/Three/`; a `../escape` template is refused. Workspace 245
passed, clippy clean. Mutation allows `..` and the refusal assertion fails.

**Selection action (2026-12-05).** The book-list selection bar has a save to
disk action: it picks a directory, renders the profile's `[ui] saveTemplate`
(default `{authors}/{title}`), and calls `builtin.save_to_disk` for the selected
books. The profile value is data, so a user can choose `{author_sort}/{series}`
without a rebuild; the command's path sanitisation and refusal rules are
unchanged. Proof: `cargo test -p lorebook-profile` → 9 passed including the
`saveTemplate` fixture; `svelte-check` 0/0 and the Vite build exit 0 for the
new action; workspace 279 passed, clippy clean. The UI click itself remains
under the WebKitGTK gate.

**Still open:** metadata mapping files.

## R2.4b — Hierarchical tag browser (PARTIAL 2026-12-05)

`facet_counts("tags")` and `facet_counts("series")` now count the union of
every descendant for each dot-separated parent (`Fantasy` includes
`Fantasy.Epic`), and emit parents that exist only as prefixes. Union — not
sum — means a book tagged both levels is counted once. Counts stay sorted by
book count then name.

**Proof:** `cargo test -p lorebook-calibre --test search facet_counts` → 1
passed: `Fantasy` has 2 books after one direct and one `Fantasy.Epic` link.
Workspace 245 passed, clippy clean. Mutation indexes only the full tag name
and the parent assertion fails.

**Colouring:** profile `[[colors]]` rules and the five `reading_status`
defaults are the R3.3 implementation; there is no count/tag combine switch to
add.

## R2.1b — Query prefixes (PARTIAL 2026-12-05)

`search_books` resolves `@name` against `saved_searches` (case-insensitive,
erroring on a missing name) and strips a leading `search:` before parsing.
Saved searches therefore compose with the UI and the CLI, which both call the
same function.

**Proof:** `cargo test -p lorebook-calibre --test search query_prefixes` → 1
passed: `@Herbert` runs the saved query, `search:title:dune` finds 2, missing
`@nope` and empty prefixes error. Workspace 246 passed, clippy clean. Mutation
disables the `@` branch and the first count assertion fails.

**Still open:** Calibre's explicit date-range syntax beyond `date()` compares.

## R3.6 — Drag to reorder views and columns (DONE 2026-12-05)

A saved view can be dragged onto another chip to take its place. The browser
sends the new order to `profile.reorder_views`, which validates that the order
names every view exactly once, rebuilds only the `[[views]]` array, and leaves
`[ui]` and every other section untouched. An unknown, missing or duplicate
name is refused before the file is written.

Custom columns use the existing `column.arrange` command: dragging a column
onto another rewrites positions and hidden flags. Move-left/move-right buttons
remain for keyboard use.

Proof: `cargo test -p lorebook-profile views_can_be` and
`cargo test -p lorebook-library-plugin profile_reorder_views` pass. Reversing
the rebuilt array fails the profile test. UI drag handlers are build-verified
(`svelte-check` 0/0, Vite build exit 0); the Hyprland/WebKitGTK gate still
prevents a click-through check.

## R3.5 — Command history (PARTIAL 2026-12-05)

`CommandRegistry` records every invocation (name, milliseconds, ok/error) in a
200-entry ring. With `LOREBOOK_COMMAND_HISTORY` set it appends JSONL and
reloads the file at construction, so history survives a restart; the desktop
app points that at `$XDG_DATA_HOME/lorebook/command-history.jsonl`.
`core.history {limit}` exposes it, the Tauri wrapper is `command_history`, and
the palette shows the recent entries when the filter is empty.

**Proof:** `cargo test -p lorebook-kernel command_history` → 1 passed: an
ok and a failed invocation survive a second registry constructed on the same
file. Workspace 248 passed, clippy clean, svelte-check 0/0, UI build ok.
Mutation removes the record call and the history is empty.

**Superseded:** replay is R3.5b and the chain editor is R5.3. **Still open:**
parameterised macros and per-step undo grouping.

## R3.3b — Profile views apply sort and grouping (2026-12-05)

Clicking a profile view now keeps it active, runs its query, shows only its
`columns` (base title/authors/formats; unknown labels are ignored, empty means
all), sorts the hit list by `sort` (`-field` for descending, numeric fields
compare as numbers) and inserts group header rows when `groupBy` is set.
`clear` releases the view.

**Proof:** svelte-check 0/0 and `node node_modules/vite/bin/vite.js build`
both succeed; workspace 251 tests and clippy unchanged. The view row logic is
UI-only, so no Rust test covers it.

**View editor (2026-12-05).** `profile.save_view` upserts one view by name in
`<library>/.lorebook/profile.toml`, preserving `[ui]`, `[keys]` and every other
section; it edits the TOML value tree rather than flattening the merged
profile. The library page has a save-view row: name, columns (the currently
applied view), sort and group-by, then the profile is reloaded and the new chip
appears.

**Proof:** `cargo test -p lorebook-profile saving_a_view` → 1 passed: the
second save keeps the file's `[ui]`/`[keys]`, matches by name and leaves one
`[[views]]` entry. `cargo test -p lorebook-library-plugin a_library_profile` →
1 passed: `profile.save_view` through the registry is visible to
`profile.load` and the keymap survives. Workspace 261 passed, clippy clean,
svelte-check 0/0, UI build ok. Mutation skips the name match and the raw TOML
has 2 views instead of 1; restored.

**Custom columns in the table (2026-12-05).** A view's `columns` can now name
custom labels as well as `title`/`authors`/`formats`. The page fetches the
visible page's custom values in one `library.custom_values_page` call
(capped at 500 ids) and renders them with the same formatter as the detail
pane, including composite strings, multiple values and series objects.

**Proof:** the `custom_columns_cover_every_non_composite_datatype` command
test now asks for two books plus an absent id and gets `calm`, `tense` and an
empty object; 501 ids is an error. Workspace 261 passed, clippy clean,
svelte-check 0/0, UI build ok. Mutation empties the per-book loop and the
`mood` assertion fails (`left: Null, right: "calm"`); restored.

**Themes and density (2026-12-05).** The profile's `ui.theme` and `ui.density`
are applied to the document root (`data-theme`, `data-density`). `light`,
`sepia` and `dark` set the estate colour tokens; `compact` tightens table row
padding and size. An absent profile leaves the system preference in charge.

**Proof:** svelte-check 0/0 and `node node_modules/vite/bin/vite.js build`
succeed; this is presentation state, so the Rust suite is unchanged at 261.

**Pane layout and width (2026-12-05).** `ui.paneLayout` accepts `right`
(default), `left` or `hidden`, and `ui.paneWidth` sets the detail pane's width
in pixels (the page clamps it to 200-800). The values are profile data applied
as `data-pane` and the `--detail-width` custom property; no Rust library code
changes.

**Proof:** `cargo test -p lorebook-profile later_layers` → 1 passed: a global
`paneLayout = "left"`/`paneWidth = 420` survives the library layer, and a
profile with no pane keys falls back to right/352. Workspace 265 passed,
clippy clean, svelte-check 0/0, UI build ok. Mutation skips the pane-layout
merge and the test reports `left: "right"`; restored.

**Still open:** drag-to-reorder.

## R2.1c — Date years and ranges (DONE 2026-12-05)

`pubdate:2020` compares the year (`strftime('%Y', ...)`), and
`pubdate:2010..2021` is an inclusive `BETWEEN` with four-digit bounds
expanded to January 1 / December 31. Bare years within ranges therefore mean
the whole year, not SQLite's `date('2020') = NULL`.

**Proof:** `cargo test -p lorebook-calibre --test search date_fields` → 1
passed: year, overlapping range and single-book range; an open range errors.
Workspace 249 passed, clippy clean. Mutation passes the raw year to
`date()` and the range assertion fails.

## R2.2c — Bulk text indexing (PARTIAL 2026-12-05)

`fts.index_all` sweeps every book with an ok EPUB/PDF/TXT source, collecting
per-book failures instead of aborting, and returns `{indexed, failed}`. The
Tauri wrapper runs it through `spawn_blocking`, so the IPC/UI thread is not
held; the UI offers "index all" beside the book-text toggle.

**Proof:** `cargo test -p lorebook-library-plugin text_index_all` → 1 passed:
two TXT books index in one sweep and "beta" finds exactly the second.
Workspace 250 passed, clippy clean, svelte-check 0/0, UI build ok. Mutation
iterates zero ids and the indexed count fails.

**Import-time indexing (2026-12-05).** `scan.import {source, mode?, index_text?}`
can index the imported book's text in the same command. The import itself is
unchanged; after the source is copied (or linked), `LibraryService::index_text`
extracts outside the lock and writes the FTS row, returning `indexedChars`.
An extraction failure becomes a warning on the import result, never a failed
import.

**Proof:** `cargo test -p lorebook-scan-plugin importing_with_index` → 1
passed: a TXT book imports with `index_text: true`, reports a positive
`indexedChars`, and `fts.text_search "beta"` finds it immediately. Workspace
257 passed, clippy clean. Mutation skips the indexing branch and the
`indexedChars` assertion fails.

**Bulk progress (2026-12-05).** The sweep reports `(done, total)` through
`index_all_text_with`; the `fts.index_all` command forwards each step as the
`fts.index.progress` kernel event, and the Tauri shell relays it to the UI as
`lorebook://fts-progress`. The text search panel shows `indexed n/total` while
the sweep runs.

**Proof:** `cargo test -p lorebook-library-plugin text_index_all` → 1 passed:
the test subscribes to the kernel event bus, sees `(0, 2)` first and `(2, 2)`
last. Workspace 262 passed, clippy clean, svelte-check 0/0, UI build ok.
Mutation renames the event and the listener sees an empty list; restored.

## R3.1 — Command metadata and permissions (DONE 2026-12-05)

`CommandSpec` already carried `undoable` and `permissions`; every spec now has
builders for both, and `invoke_as(name, args, Some(granted))` refuses a call
that lacks a declared permission (`CommandError::Denied`). `invoke` passes
`None` and remains the trusted desktop path. `book.update`, `book.set_cover`
and `book.bulk_update` declare `undoable` + `library.write`; command names are
the stable ids used by the palette, keymap, chains and CLI.

**Proof:** `cargo test -p lorebook-kernel command_specs` → 1 passed: the spec
lists undo/permission, an empty grant is denied, the grant and trusted path
succeed. Workspace 251 passed, clippy clean. Mutation disables the grant check
and the denial fails.

**Still open:** a server surface that supplies grants and finer per-command
permission names.

## R3.2b — Key chords (2026-12-05)

Profile `keys` may bind sequences (`"g g" = "library.list"`). A key that is
both unbound and a sequence prefix starts a one-second chord; the next key
completes it, Escape cancels, and a timeout clears the prefix. Single-key
bindings keep their existing path.

**Proof:** svelte-check 0/0 and the UI build pass; no Rust changed.

## R3.5b — Replay (2026-12-05)

History entries now carry their argument object, and `core.replay {name?}`
re-runs the most recent successful non-replay command (optionally filtered by
name) through the same registry, so replay is not a second execution path.

**Proof:** `cargo test -p lorebook-kernel core_replay` → 1 passed: `test.echo
{"n":1}` runs twice via replay and a third time by name. Workspace 252 passed,
clippy clean. Mutation stores null arguments and the replay result mismatches.
