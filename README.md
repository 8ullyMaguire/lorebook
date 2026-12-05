# Lorebook

A local-first ebook library manager. Reads and writes **Calibre libraries
directly** — the same `metadata.db` your existing library uses — so an existing
library is usable immediately. Import can copy into the library (the default),
symlink to keep the bytes where they are, or reference files in an explicit
Lorebook-only mode.

Rust core, Tauri desktop shell, SvelteKit UI. The direction is a general,
configurable Calibre replacement: Calibre-compatible core, vim-like surface.
See `docs/ROADMAP.md`.

| Document | What it is |
|---|---|
| `docs/SPECIFICATION.md` | The product spec - what it is and why |
| `docs/PLAN.md` | The implementation plan - sequence, exact files, per-step verification |
| `docs/ROADMAP.md` | Direction and stages: general Calibre replacement, configurable surface, Citadel comparison |
| `docs/REMAINING.md` | The live checklist from R0 to R6, and the standing rules for each turn |
| `docs/PLUGIN-KERNEL.md` | The plugin kernel: effects, coeffects, core-as-plugin, lifecycle and tests |
| `docs/CALIBRE-PROVENANCE.md` | How Calibre compatibility is verified, and how to re-verify after an upgrade |

Start with `docs/ROADMAP.md` for direction and `docs/PLAN.md` to implement; the
plan references the spec for design reasoning rather than restating it.

## Status

**Direction (2026-12-05).** Lorebook is now aimed at a general, configurable
Calibre replacement — Calibre-compatible core, vim-like surface — not a
fanfiction-first manager. The fanfiction column set is a preset. See
`docs/ROADMAP.md` for the stages, the Citadel feature comparison, and the
decisions recorded in §7.

**M1-M3 backend, the plugin kernel, and the library and scan plugins are built.**
320 tests pass. **R0 is complete**; **R1 is complete**: `v0.1.0` is published
with signed updater artifacts and a validated `latest.json`, and the release
binary is bit-reproducible. External OS code signing, Linux aarch64, and a live
install round trip from an older build remain open. The read-only-library and
extraction slices are done. The custody
wire runs from a folder through embedded metadata (with the filename as
fallback) and dedupe into the inbox, a managed import copies a file into the
Calibre book layout with its cover, a missing file can be located again, and a
read-only library refuses every write. `calibredb` itself lists a managed
import. The UI has scan, inbox, missing-file, locate, read-only and
metadata-warning views. The webview is verified under Xvfb; WebKitGTK still does
not paint under this Hyprland session, so that display path remains unverified.

Known gaps (`docs/REMAINING.md` owns the current list):
- OS notarisation/Authenticode and Linux aarch64.
- A live update install from an older installed build.
- WASM file/network capabilities, plugin signing/trust, and pinned artifact
  provenance for the committed `.wasm` bundle.
- Persistent/labelled undo and grouped chain undo.
- OPDS by-author/by-tag navigation and thumbnails.
- CLI `--profile`, `config`, extra output formats, and completions.
- In-library conversion (the current converter exports only).

Done:
- Open an existing Calibre library; create a new one Calibre can open.
- Read and write Calibre's own tables (`books`, `authors`, `tags`, `series`,
  `data`, `identifiers`, link tables) **unmodified**.
- Register the SQL functions Calibre's triggers call, so Calibre's own triggers
  compute `sort`, `uuid` and page counts exactly as they would under Calibre.
- Reimplementation of `title_sort`, `author_sort`, `concat` and `sortconcat`
  transcribed from Calibre 9.15 source, byte-exact against Calibre's own Python
  across 103 cases.
- Filename parsing (`crates/lorebook-parse`, built 2026-09-29) with a 33-case
  table, measured against Calibre's own save format. The scan now calls it, so
  a scanned file carries its parsed title, author, series and tags.
- Additive, namespaced tables for Lorebook's own data (`book_sources`,
  `scan_roots`, `reading_state`, …), applied idempotently and invisible to
  Calibre.
- Tauri v2 shell and SvelteKit UI: open or create a library, page through its
  books, see one book's detail, scan a folder, resolve an inbox pair, and see
  missing files.
- Plugin kernel (`crates/lorebook-kernel`, 17 tests): revertible effects,
  declared service dependencies, dependency-driven activation, cycle and
  duplicate detection, plus core replacement/unload/reinstall. `lorebook.core`
  is a plugin providing `commands`, `events` and `config`; the Tauri shell
  loads it and exposes `kernel_commands` / `kernel_invoke`.
- WASM plugin host and ten first-party modules: duplicate audit, page count,
  quality check, ISBN extraction, reading lists, metadata cleanup, author
  counts, series management, import-list resolution and reading goals. The
  header's `plugins` panel installs, reloads and uninstalls them; manifests
  grant only the commands each module calls.
- `lorebook.library` owns the open library and publishes `library.open`,
  `library.create`, `library.close`, `library.path`, `library.list`,
  `library.get` as commands. The Tauri commands are thin adapters over those
  ids; unloading the plugin removes the service and every command.
- `lorebook.scan` registers `scan.run`, `scan.inbox`, `scan.resolve`,
  `scan.missing`, `scan.locate`, `scan.import`, `scan.import_book` and
  `scan.adopt`. It depends on `lorebook.library` for the open connection, so
  there is one writer. `scan.import` defaults to a managed copy, supports a
  symlink as the no-copy option, and keeps `reference` as the explicit
  Lorebook-only mode. `scan.locate` heals a missing source only when the
  format matches and, unless forced, the bytes match the recorded hash.
- Read-only libraries: `open_library_read_only` uses SQLite's own read-only
  flag and a 5s busy timeout; the library and scan plugins refuse writes with
  a product message and the UI marks the mode. Additive Lorebook tables are
  not created just by opening a library for reading.

Verified:
- Our listing of a Calibre-created library is identical to `calibredb list` —
  same books, authors, tags, series, and the same article-stripped ordering.
- A managed import is listed by Calibre 9.19's own `calibredb list`, title and
  author intact (`calibredb_lists_a_managed_import`).
- 213 cargo tests, `svelte-check` clean, clippy clean across the workspace.
- 11 end-to-end checks against a real `calibre` binary, in both directions.
- The duplicate-pair test is mutation-checked: removing the `pair_is_known`
  guard makes a rescan re-propose the same pair (`left: 1, right: 0`) and the
  test goes red.


**Audit 2026-10-04.** Claims re-verified rather than trusted:

| claim | measured |
|---|---|
| 117 cargo tests (audit) | **117 passed, 0 failed, 0 ignored** on 2026-10-04; **320 passed** on 2026-12-05 after the plugin kernel, library/scan plugins, parser wiring, dedupe-to-inbox, import, read-only, extraction, editor, WASM host and first-party plugins |
| clippy clean | `cargo clippy --workspace --all-targets`, no output |
| tree clean | 0 modified |

The 6.8 GB this repo appeared to occupy is **not** source: `.git` is 956 KB and `target/` is
6.5 GB of build cache. Current source is **32,419 lines across 54 `.rs` files** in 16 crates plus the Tauri shell
(`lorebook-builtins`, `lorebook-calibre`, `lorebook-cli`, `lorebook-core`, `lorebook-extract`,
`lorebook-interop-check`, `lorebook-kernel`, `lorebook-library-plugin`, `lorebook-metadata`,
`lorebook-opds`, `lorebook-parse`, `lorebook-profile`, `lorebook-scan`, `lorebook-scan-plugin`,
`lorebook-template`, `lorebook-wasm`). `target/` is correctly gitignored.

**M1's open item is not fixable here.** M1's final hop — webview loads the UI, IPC round
trip — is unverifiable in this environment: the app launches and its window maps, but the
window does not paint, so there is nothing to assert against. It needs a display. That is an
environment fact, not an unfinished feature, and `docs/PLAN.md` M1.4 already records exactly
what was and was not checked.

### M2 — Storage model

Done:
- **A book's identity is its bytes.** BLAKE3 content hashing, streamed so a
  900 MB scanned PDF does not need 900 MB of memory. The stored value is
  versioned (`blake3:<hex>`), so a hash from a different build is recognisable
  rather than silently mismatching.
- **Directory scanning** in a new `lorebook-scan` crate. Recursive or
  shallow, format-filtered, incremental: an unchanged file (same size and mtime)
  is not re-hashed, which is what makes a re-scan cheap.
- **Duplicate detection by content.** A file whose hash is already in the
  library adds no book — it becomes another source on the book that exists. The
  same bytes as `.epub` and `.pdf` is one book with two sources.
- **Absence is a state, never a deletion.** A file that has vanished is marked
  `state = 'missing'`; the row and the book survive, because the file may be on
  an unmounted drive. When the drive comes back the state clears itself.
- **Never silently adopt.** A scan can only ever write `reference` or `symlink`
  rows. The only function that can produce `managed` is `adopt_source`, which
  copies the file into the library and is not reachable from `scan`. Tested, not
  asserted: a `kind` is just a string in a database, so a scan of a tree
  including a symlink asserts that no row is managed.
- **Symlinks are opt-in.** Following is off by default, because a symlink into a
  home directory turns "scan my books folder" into "hash my entire filesystem".

Verified: 85 cargo tests at M2 (M2 adds 25), clippy clean across the workspace, and
the 11-check real-Calibre interop suite still passes — extending the library has
not broken Calibre reading it.

Not done in M2: the scan was not exposed over IPC to the UI, and a scanned
book was titled from its filename stem. R0 closed both: `lorebook.scan` exposes
the scan, the parser feeds new books, and the UI has an inbox.

Not done: M1's window-level check — the app starts and the window maps, but
WebKitGTK does not paint under this Hyprland session, so the UI itself is
unverified. The scan/parser/dedupe/inbox path **is** wired into the UI and is
registered as `lorebook.scan`; the library is `lorebook.library`. R0 still
lacks a live webview check. Everything from search,
templates and columns onward is R2-R6 in `docs/ROADMAP.md`; `book_sources` and
the additive schema are in place for them.

### M3.2 / M3.3 — Version-aware dedup, and the inbox

Done:
- **Version-aware dedup.** Same work, different format → one book, many
  sources. Same work, same format, different files → **proposed, never merged
  silently**, because silently merging two files is the one irreversible thing
  a library tool can do to a user's collection.
- **The inbox.** Every uncertain decision lands in `inbox_items` with the
  evidence that produced it. The user resolves; the app never guesses
  destructively. Three answers per pair — merge, keep separate, defer — and
  deferring leaves the row byte-for-byte as it was.
- **A merge is all or nothing.** It runs in a transaction: a refusal (both
  sides hold the same format, or one side has no usable source) leaves the
  library untouched rather than half-merged.
- **Refusals are refusals, not failures.** Same format on both sides cannot be
  merged, because `book_sources` is `UNIQUE(book, format)` and the only way
  "through" would be to drop a file the user still has. The loser keeps its own
  path, hash, kind and state when it does move.

Verified: 320 cargo tests, clippy clean across the workspace, and the 15-check
real-Calibre interop suite still passes.

**The bug that was hiding under two broken tests.** `calibre_schema.sql` never
created the `annotations` table, while Calibre's own `books_delete_trg` does
`DELETE FROM annotations WHERE book=OLD.id`. So **every book deletion on a
library we create failed** — and a merge is exactly a book deletion, meaning
this milestone could never once complete a merge on a real library. Falsified
rather than asserted:

```
WITHOUT annotations (old)    DELETE FAILS  no such table: main.annotations
WITH annotations (fixed)     DELETE OK     (books left: 1)
Column-for-column against real Calibre 9.15: True
```

It survived three stacked reasons, each individually sufficient: the two tests
that would have caught it were themselves broken and red for an unrelated
reason; SQLite resolves a trigger body lazily, so creating a library and every
non-delete path passed; and the real-Calibre fixture *has* the table, so
anything tested against it was immune. `tests/schema_completeness.rs` now
compares the tables the cascade trigger names against the tables the schema
creates, and deletes a book for real on a library we build. Its
guard-on-the-guard test exists because a check about absence passes just as
happily when it matches nothing.

**A test can fail for the wrong reason, which is as uninformative as one that
never failed.** The two red tests blamed the merge path. The merge was right —
it was correctly refusing to merge a book with no file behind it, and the tests
were asserting a fiction about the Calibre fixture. Fixing the wrong reason is
what exposed the real bug underneath.

## The interop problem, in one paragraph

Calibre registers `title_sort()` and `uuid4()` as Python functions on its SQLite
connection, and its `books_insert_trg` trigger calls both. Those functions only
exist while Calibre has the database open, so any other SQLite client fails on
the first insert with `no such function: title_sort`. This crate implements
them in Rust and registers them, so Calibre's triggers keep working untouched.
That is the whole design: **we supply the functions Calibre's triggers call,
rather than replacing or disabling the triggers.**

## Layout

```
crates/lorebook-core       domain types (Book, BookSource, SourceKind, …)
crates/lorebook-calibre    Calibre metadata.db interop
  src/functions.rs         Calibre's SQL functions, transcribed from its source
  src/calibre_schema.sql   generated from a real library — do not hand-edit
  src/additive.sql         Lorebook's own tables
  tests/interop.rs         27 tests against a real Calibre database
  tests/matches_calibre.rs differential test vs Calibre's own Python
  tests/interop_with_calibre.sh   11 end-to-end checks against a real binary
crates/lorebook-parse      filename parsing, 33-case table
crates/lorebook-scan       scan, content hashing, dedupe, inbox, resolve, import
crates/lorebook-kernel     plugin runtime, commands, events, config
crates/lorebook-library-plugin  lorebook.library: owns the open library
crates/lorebook-scan-plugin     lorebook.scan: scan/inbox/import commands
crates/lorebook-interop-check  helper binary used by the shell test
tools/                     extract_schema.py, gen_calibre_expected.py
fixtures/                  a real Calibre 9.15 metadata.db, used by the tests
```

## Building and testing

```sh
cargo build
cargo test          # 320 tests, no external dependencies needed
```

The end-to-end interop test needs `calibre` on `PATH` and exits 77 (skip)
without it:

```sh
bash crates/lorebook-calibre/tests/interop_with_calibre.sh
```

Regenerating the Calibre-derived files after a Calibre upgrade:

```sh
git clone --depth 1 --filter=blob:none --sparse \
  https://github.com/kovidgoyal/calibre /tmp/calibre
cd /tmp/calibre && git sparse-checkout set src/calibre/ebooks src/calibre/utils
cd -
python3 tools/extract_schema.py                       # needs `calibre` binary
CALIBRE_SRC=/tmp/calibre python3 tools/gen_calibre_expected.py
cargo test -p lorebook-calibre
```

## Testing philosophy

Interop claims are only worth as much as the evidence behind them, so there are
three independent layers, and a change to any Calibre-facing behaviour has to
pass all three:

1. **Unit tests** pin the behaviour that matters and the cases that are easy to
   get wrong.
2. **A differential test against Calibre's own Python.** The first version of
   `title_sort` here was written from observed behaviour and used an article
   list that was wrong in 10 of 13 entries; Calibre's English list is `A`,
   `The`, `An`. Reading Calibre's source is what caught it, and the differential
   test is what keeps it caught.
3. **End-to-end against a real `calibre` binary**, in both directions: a library
   we create that Calibre reads, and a library Calibre creates that we read.

## Stack and language policy

What this repo is: a Rust workspace (edition 2021) — `lorebook-core`,
`lorebook-calibre`, `lorebook-scan`, `lorebook-parse`,
`lorebook-interop-check` — behind a Tauri 2 desktop shell, with a SvelteKit
(Svelte 5, adapter-static) UI in `ui/`.

The estate default for new work is an axum + Postgres core, a SvelteKit front
end, the shared design tokens for anything that draws a UI, and contracts
between services — work-manifest v1, OpenAPI, RSS/ActivityPub — instead of a
shared database. Services read each other's published contracts; they do not
read each other's tables.

This repo is the default, with one deviation that follows from what it is: it
is a desktop application first, so the axum + Postgres half does not apply to
the desktop core. Its store is Calibre's own `metadata.db`, read and written in
place, and that is the product rather than a shortcut around it. An optional
read-only server (R4) is a second binary over the same core, not a second store.
The SvelteKit and design token parts do apply.

The rules that apply to every repo in the estate are in
`10-Projects/estate-master-prompt.md` in the secondbrain vault.
