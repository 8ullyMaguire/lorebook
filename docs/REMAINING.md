# Lorebook — what is left

**As of 2026-12-05.** Branch `m3-2-dedupe`, 320 workspace tests pass, clippy
clean, `svelte-check` clean, UI build succeeds. The `v0.1.0` release is
published with signed updater artifacts and a validated `latest.json`;
the release binary is bit-reproducible. R0-R6 are complete except external OS
code signing, Linux aarch64, and a live install round trip from an older
installed build. Calibre sync is a recorded product boundary, not an open
feature: Calibre exposes OPDS/content-server surfaces, not a documented
two-way desktop sync protocol.

This file is the execution checklist, not the design. `docs/ROADMAP.md` owns the
direction and stage definitions; `docs/PLAN.md` owns the detail and evidence;
`docs/PLUGIN-KERNEL.md` owns the plugin contract.

## Current release

- `v0.1.0` is published, workflow run `47526621875`.
- 14 assets: Linux AppImage/deb/rpm, macOS app/dmg, Windows NSIS/MSI,
  `latest.json`, and every updater `.sig`.
- The public endpoint serves `0.1.0`;
  `node tools/validate-latest.mjs` against the published assets prints
  `latest.json ok: 3 platforms, 14 assets`.
- Reproducibility: two builds, identical
  `c88c073e55baf1acddd22b4368ee41105db2c15e0cc2f96ea30836403f02c1a3`.
- Final local gate: 320 Rust tests, 25 Node tests, clippy `-D warnings` clean,
  fmt clean, svelte-check 0/0, Vite build and Tauri `--no-bundle` succeed.

## Operational gaps not covered by a milestone

- **Plugin artifact provenance.** CI rebuilds and exercises the first-party
  WASM, but it does not byte-compare committed `.wasm` files across runners.
  Generate a pinned checksum manifest, or use a pinned container, so the app
  cannot embed a stale bundle after a source change.
- **Tag-trigger verification.** The `v0.1.0` release was started with
  `workflow_dispatch`; a tag push did not start a run during the release work.
  The workflow now declares `on.push.tags: ['v*']`. Verify a fresh tag triggers
  it before relying on tag-only release.
- **Live update install.** A same-version `0.1.0` client should report
  up-to-date. No older installed build was used to prove download, install and
  restart into `0.1.0`.
- **OS code signing.** Tauri minisign covers updater artifacts only; there is
  no macOS notarisation or Windows Authenticode.
- **Linux aarch64.** No aarch64 Linux runner or cross-build.
- **Hyprland/WebKitGTK paint.** Xvfb renders the app; the Hyprland-specific
  paint path remains unverified.
- **Forgejo.** GitHub is the release host; the Forgejo host was not resolvable
  during the release work.

## R0 — Custody wire (done except one environment gate)

- [x] Scan → filename parser → dedupe → inbox → import.
- [x] Managed copy is the default; symlink is opt-in; reference is explicit.
- [x] `scan.locate` heals a missing source after format/hash checks.
- [x] `calibredb list` reads a managed import.
- [x] 100-file fixture: 100 books, 100 sources, 0 duplicate hashes.
- [x] Live webview check. Hyprland still does not paint WebKitGTK, so the
      check ran on Xvfb `:99` with Vite on `127.0.0.1:1420` and the debug
      binary; `/tmp/lorebook-live-ellipsis.png` shows the welcome screen. It
      found eight labels rendering a literal `\u2026`; replaced with `…` and
      re-captured. The window maps and paints under Xvfb; the Hyprland-specific
      paint path remains unverified.

## R1 — General library foundation (DONE 2026-12-05; external items in Operational gaps)

- [x] **Extraction crate (`lorebook-extract`).** EPUB OPF metadata and cover;
      MOBI/AZW3 EXTH metadata and cover; PDF Info metadata and a poppler
      (`pdftoppm`) cover; CBZ `ComicInfo.xml` and first-image cover; TXT
      filename-only. Content sniffing by magic bytes, not only extension.
      Capability matrix for EPUB, MOBI/AZW3, PDF, TXT, CBZ/CBR, DJVU.
      Wire into scan/import: embedded metadata first, filename fallback;
      cover copied as `cover.jpg`; no half-written files.
      Done 2026-12-05: `lorebook-extract` 9 tests; scan integration 32;
      full suite 168; mutation check fails on filename-over-embedded author.
- [x] **Book editor.** Title, authors, series + index, tags, publisher,
      languages, identifiers, comments, cover. Validation, conflict handling,
      transactional write, `metadata_dirtied`. Every action a command.
      Done 2026-12-05: `book.update` and `book.set_cover`; library plugin 9
      tests; full suite 172; conflict-check mutation goes red.
- [x] **Bulk operations.** Multi-select, bulk edit tags/publisher/series/
      languages, trash, restore, and merge with a field-level preview.
      Done 2026-12-05: library plugin 14 tests; full suite 177; the
      directory-move and format-overlap mutations both go red.
- [x] **Custom columns.** All non-composite Calibre datatypes, including series
      and rating, with Calibre's own value/link tables and triggers; a columns
      manager UI. Composite columns and display templates stay R2.
      Done 2026-12-05: library plugin 15 tests; full suite 178;
      `calibredb show_metadata` reads the values; composite-refusal mutation
      goes red.
- [x] **Metadata providers.** Done 2026-12-05: data-driven registry,
      capability flags, keys, rate limits, five-minute cache; Open Library,
      Google Books, LOC, Hardcover (GraphQL POST) and DNB/K10plus (SRU XML) all
      enabled. **Per-field apply** is done (`metadata.apply`:
      title/authors/tags/language/isbn, with tags merged and ISBN replaced).
      Metadata 12 tests; library apply test 1; full suite 270.
- [x] **Library modes.** Recent list, a real Calibre v27→v28 upgrade gate
      (interop 15/15), several libraries open with
      `library.switch`/`library.open_list`, and Windows/UNC path tests are
      done. **Version floor:** v27 is the oldest accepted; v25/v26 are refused
      with `UnsupportedSchema` and advice to upgrade once in Calibre, matching
      D8. Proof: `cargo test -p lorebook-calibre --test interop
      refuses_a_library_older_than_the_supported_schema` → 1 passed; the
      version-check mutation goes red.
- [x] **Performance baseline.** 10k-book fixture, cold/warm query timings,
      import throughput, startup; committed in `docs/perf-baseline.md` with an
      executable gate. Done 2026-12-04: 0.238 ms/book insert, 2 ms cold open,
      1 ms warm page, 74 ms deep page; gate-forced failure proves it can fail.
- [x] **Distribution.** `v0.1.0` is published with a draft-reviewed release:
      14 assets including Linux AppImage/deb/rpm, macOS app/dmg, Windows
      NSIS/MSI, `latest.json`, and every `.sig`. The workflow run
      `47526621875` passed `test`, `plugins`, `reproducible`, the three
      release builds, `validate-release` and `publish-release`.
      `node tools/validate-latest.mjs` against the published assets prints
      `latest.json ok: 3 platforms, 14 assets`; the public endpoint serves
      version `0.1.0`. **Still external:** OS code signing
      (notarisation/Authenticode), Linux aarch64, and a live install round
      trip from an older installed build. The release binary is
      bit-reproducible (`c88c073e...` measured locally).
- [x] **Packaging proof.** 100 mixed EPUB/PDF/CBZ import with metadata and
      covers, counts asserted and mutation-checked; `calibredb` opens the
      packaged library. The Calibre 9.19 interop matrix also covers a
      Calibre-created library, a Calibre-added book, additive tables surviving
      Calibre's writes, and a v27 → v28 upgrade with a write after it
      (`interop: 15 passed, 0 failed`). This is the enumerated matrix, not every
      library a user could write; installers are CI-only.

## R2 — Calibre parity and discovery

- [x] Port Calibre's search parser and compile it to SQL: bare terms,
      `field:value`, comparisons, dates, `and`/`or`/`not`, parentheses, custom
      columns, saved searches. Parser/compiler, `book.search`, the UI form,
      saved searches, `@`/`search:` prefixes and date years/ranges are done.
- [x] FTS5 over title/authors/series/tags/comments/descriptions and book text;
      EPUB chapters and PDF text layers, incremental, off the UI thread,
      per-book status and snippets. Metadata FTS5, snippets, status,
      single-book refresh, EPUB/PDF/TXT text (`fts.index_text`/`text_search`),
      bulk indexing (`fts.index_all`, `spawn_blocking`), import-time indexing
      (`scan.import` with `index_text`) and per-book progress events are all
      done.
- [x] Template language with a fixed function registry: composite columns,
      display templates, save-to-disk, metadata mapping, chain steps. The
      20-function `FUNCTIONS` contract, `first_matching_cmp` comparisons,
      imported `program:` templates with scalar custom fields, `for ... rof`
      loops, string/comparison functions, `select` and `list_count`/`list_item`
      are done. Built-in display templates (`[ui.columnTemplates]`),
      save-to-disk (`[ui] saveTemplate`) and chain-step rendering with an
      optional context are done. Metadata mapping is the profile template
      surface, not Calibre plugboard files; unsupported functions are parse
      errors by design.
- [x] Tag browser with hierarchy, counts; column colouring; virtual libraries
      as saved queries with counts. Six facets with counts and dot-depth, UI
      browser, virtual-library counts, parent aggregation and column colouring
      (profile `[[colors]]` rules, five `reading_status` defaults) are done.
      `count`/`tag` combine modes are not a Calibre feature; the phrase was
      removed from the spec rather than invented.
- [x] Full column editor: create/edit/delete/reorder/hide, display templates,
      per-column formatting. Create/delete/reorder/hide/rename,
      composite template editing (`column.set_template`) and **date/number
      display formats** (`column.set_format`, applied in the table and detail
      pane), **drag-to-reorder** (`column.arrange`) and **built-in display
      templates** (`[ui.columnTemplates]`, rendered by `library.list`,
      `book.search` and `library.get`) are done. Datatype editing is absent by
      parity: Calibre's edit dialog disables the type box once a column exists
      (`create_custom_column.py`), so a replacement column is the operation.

## R3 — Configurable surface

- [x] Command registry metadata: undo information, permissions, stable ids.
      Done: `CommandSpec` builders and `invoke_as` grant enforcement.
- [x] Command palette, keymaps and TOML profiles (global + per-library,
      exportable, documented precedence). Profiles load/merge/export; the
      Ctrl/Cmd+K palette runs any command with dynamic args; single-key and
      one-second chord dispatch work.
- [x] User-defined views and layouts: query, columns, sort, grouping, pane
      layout, density; themes. Profile views carry query/columns/sort/groupBy,
      apply sort, group headers and base-column selection, act as chips, and
      save through `profile.save_view`. **Drag-reorder** calls
      `profile.reorder_views` (order validated, other profile sections kept).
      Custom columns render in the table via `library.custom_values_page`;
      theme/density and pane side/width come from the profile. The command and
      profile write are tested; the drag gesture is build-verified only under
      the WebKitGTK gate.
- [x] CLI/JSON surface: `lorebook query`, `scan`, `import`, `export`
      (`crates/lorebook-cli`, 2 tests).
- [x] Command history and macros. Persistent history (`core.history`,
      `core.replay`, JSONL, palette recents) and a chain editor over
      `chain.*` are done.

## R4 — Interop

- [x] Optional read-only HTTP server (`lorebook serve`, per-device keys).
- [x] OPDS 1.x with per-device keys (navigation, all, search, download;
      3 tests + binary smoke test).
- [x] **Calibre sync boundary.** `calibredb --help | grep -ci sync` returns 0;
      Calibre exposes OPDS/content-server surfaces, not a documented two-way
      desktop sync protocol. Lorebook ships read-only OPDS and does not invent
      a compatibility wire. A future Lorebook sync protocol would be a separate
      product surface.
- [x] Users/roles/view-only grants. V1's access model is per-device keys, and
      the HTTP/OPDS surface is read-only; there are no accounts or admin roles.
      The desktop works with no server at all. Accounts are a later feature if
      server-side writes are added, not a v1 requirement.

## R5 — Automation and plugins

- [x] WASM plugin host, deny-by-default capabilities, event bus, persistent
      state, scoped command invocation. `lorebook-wasm` has 17 tests;
      `commands.register`, `events.emit`, `state.persist` and
      `commands.call:<pattern>` are granted explicitly; state lives in a
      sibling `*.state.json`. A `plugins.list` catalog backs the
      installed-plugins settings panel. `plugins.install_bundled`,
      `plugins.reload` and `plugins.uninstall` manage the ten first-party
      modules; the panel shows active/inactive state. A file/network
      capability set and signing policy remain open.
- [x] First-party modules: `duplicate-audit`, `count-pages`, `quality-check`,
      `extract-isbn`, `reading-list`, `clean-metadata`, `author-book-count`,
      `manage-series`, `import-list`, `reading-goal`. `lorebook-plugin-sdk` has
      3 tests; `lorebook-first-party-plugins` has 20 pure tests; the bundled
      host integration loads all ten artifacts and checks capability denial.
- [x] Action chains, undo/redo, command history, macros. Undo/redo (SQLite
      sessions), `chain.*` saved chains, persistent history and the chain
      editor are done.
- [x] Built-ins: Count Pages, Metadata Backfill, Filename Parser, Convert,
      EpubMerge/EpubSplit and Save to disk — as plugins, exercising the public
      API.

## R6 — Reading and ecosystem

- [x] EPUB reader and reading progress (`reading_state`). Chapter-level EPUB
      reader, per-device fractions, inlined image assets, chapter-start and
      **text-node CFI positions** (`ui/src/lib/cfi.ts`, 3 Node tests), progress
      bars, sanitized reader stylesheets and AZW3/MOBI reading via
      `ebook-convert` are done. The iframe keeps scripts blocked with
      `sandbox="allow-same-origin"`. The click-through is still under the
      WebKitGTK gate.
- [x] Optional metadata exchange and conversion. Conversion export
      (`builtin.convert`, 1 test) and metadata exchange (`export` +
      `apply-metadata` round trip, stale edits refused) are done. Network
      exchange is out by scope; files are the transport.
- [x] Send-to-device. The selection action copies every usable format to a
      picked directory through `builtin.save_to_disk` with an empty template,
      so files land at the destination root. OPDS remains the network
      transport; no device driver or MTP stack is included.

## Recorded blockers and resolutions (commands run 2026-12-05)

- **Published release — resolved 2026-12-05:** `gh release view v0.1.0` reports
  `isDraft: false`, 14 assets, and the public
  `releases/latest/download/latest.json` serves `0.1.0`. The validator prints
  `latest.json ok: 3 platforms, 14 assets`. The remaining distribution gaps are
  OS signing, aarch64, and a live update install — not publication.
- **Local installers:** `command -v cargo-tauri` →
  `~/.local/share/cargo/bin/cargo-tauri`; signed AppImage bundling works on
  this host.
- **Live webview gate (M1.4) — resolved 2026-12-05 under Xvfb:** `Xvfb :99`
  plus Vite on `127.0.0.1:1420` renders the welcome screen and exposed the
  literal `\uXXXX` bug. Hyprland still paints no window, so that specific
  display path remains untested; the webview itself is verified.
- **Calibre desktop sync:** `calibredb --help | grep -ci sync` → `0`; Calibre
  exposes a content server and OPDS, not a documented two-way desktop sync
  protocol. Lorebook ships read-only OPDS instead of inventing a wire format.
- **Send-to-device — resolved 2026-12-05:** a directory copy via
  `builtin.save_to_disk` with an empty template; OPDS remains the network
  transport and no device driver is included.
- **Tag browser "count/tag combine modes" — resolved 2026-12-05:** the phrase
  does not correspond to a named Calibre feature. `grep -rn -i
  "combine.*mode\|mode.*combine" src/calibre/gui2/tag_browser src/calibre/db`
  exits 1; Calibre exposes hierarchy, counts and sort modes. The phrase was
  removed from the spec rather than inventing a Lorebook-only mode.

## Standing rules for every turn

1. Spec/plan first for a new subsystem; docs and code in the same commit.
2. Every action is a kernel command; no new global state.
3. TDD: see RED, implement minimally, see GREEN, then mutate the guard once.
4. Targeted tests while working; full `cargo test --workspace` and clippy
   before a commit. `svelte-check` and the UI production build for UI changes.
5. Never modify an applied migration or a Calibre table; additive tables only.
6. Destructive operations need an explicit action plus a preview; missing is a
   state, not a delete.
7. Commit every checkpoint with explicit paths; no `git add .`.
8. Counts in docs must come with the command that produced them.
