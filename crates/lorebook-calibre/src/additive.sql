-- Lorebook additive tables (spec §4).
--
-- These are OURS. Calibre's own tables are read and written unmodified; these
-- are additional tables in the same database, which Calibre ignores because it
-- does not know them. Nothing here ALTERs a Calibre table, so a Calibre
-- install that has never seen this app still works, and a library this app has
-- extended is still a valid Calibre library.
--
-- Idempotent: every statement is IF NOT EXISTS, so this runs on every open.
--
-- Every table is STRICT, so SQLite rejects any column type outside
-- INT/INTEGER/REAL/TEXT/BLOB/ANY. That rules out TIMESTAMP and DATETIME, so
-- timestamps are TEXT — which is also what Calibre itself stores, so a
-- timestamp written by one is readable by the other.

PRAGMA foreign_keys = ON;

-- Schema/app bookkeeping. `key`/`value` rather than columns, so adding a
-- setting is not a migration.
CREATE TABLE IF NOT EXISTS app_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

-- Per-book-per-format file origin (spec §4 book_sources).
--
-- The content hash is the merge key, not the path: the same file reachable by
-- two scan roots is one book (§3.4). `kind` decides whether we may ever touch
-- the file; `state` is a visible state, not an error to hide.
CREATE TABLE IF NOT EXISTS book_sources (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    book          INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format        TEXT    NOT NULL COLLATE NOCASE,
    kind          TEXT    NOT NULL CHECK (kind IN ('managed','reference','symlink')),
    path          TEXT    NOT NULL,
    size          INTEGER NOT NULL DEFAULT 0,
    mtime_ns      INTEGER NOT NULL DEFAULT 0,
    content_hash  TEXT    NOT NULL DEFAULT '',
    state         TEXT    NOT NULL DEFAULT 'ok'
                          CHECK (state IN ('ok','missing','moved','conflict')),
    superseded_by INTEGER REFERENCES book_sources(id) ON DELETE SET NULL,
    confidence    REAL    NOT NULL DEFAULT 1.0
                          CHECK (confidence >= 0.0 AND confidence <= 1.0),
    UNIQUE (book, format)
) STRICT;

CREATE INDEX IF NOT EXISTS book_sources_hash_idx  ON book_sources (content_hash);
CREATE INDEX IF NOT EXISTS book_sources_state_idx ON book_sources (state);
CREATE INDEX IF NOT EXISTS book_sources_path_idx  ON book_sources (path);

-- Watched folders (spec §4 scan_roots).
CREATE TABLE IF NOT EXISTS scan_roots (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    path            TEXT    NOT NULL UNIQUE,
    recursive       INTEGER NOT NULL DEFAULT 1,
    include         TEXT    NOT NULL DEFAULT '*.epub;*.mobi;*.azw3;*.pdf;*.cbz;*.cbr',
    exclude         TEXT    NOT NULL DEFAULT '',
    follow_symlinks INTEGER NOT NULL DEFAULT 0,
    last_scan_at    TEXT
) STRICT;

-- Incremental scan bookkeeping: (path, size, mtime) is the cheap check, so a
-- rescan skips hashing a file that has not changed (§3.4).
CREATE TABLE IF NOT EXISTS scan_state (
    root        INTEGER NOT NULL REFERENCES scan_roots(id) ON DELETE CASCADE,
    path        TEXT    NOT NULL,
    size        INTEGER NOT NULL,
    mtime_ns    INTEGER NOT NULL,
    last_seen_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (root, path)
) STRICT;

-- Per-file pipeline output with provenance (spec §4 curation_signals).
CREATE TABLE IF NOT EXISTS curation_signals (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    book       INTEGER REFERENCES books(id) ON DELETE CASCADE,
    stage      TEXT    NOT NULL,
    signal_type TEXT   NOT NULL,
    value      TEXT    NOT NULL,
    confidence REAL    NOT NULL DEFAULT 1.0,
    source     TEXT    NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
) STRICT;

CREATE INDEX IF NOT EXISTS curation_signals_book_idx ON curation_signals (book, stage);

-- Items awaiting a user decision (spec §4 inbox_items).
CREATE TABLE IF NOT EXISTS inbox_items (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    book       INTEGER REFERENCES books(id) ON DELETE CASCADE,
    reason     TEXT    NOT NULL,
    suggestion TEXT    NOT NULL DEFAULT '',
    confidence REAL    NOT NULL DEFAULT 1.0,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    resolved_at TEXT,
    resolution TEXT
) STRICT;

CREATE INDEX IF NOT EXISTS inbox_items_unresolved_idx
    ON inbox_items (resolved_at) WHERE resolved_at IS NULL;

-- The second half of a dedup decision, added for spec §3.6 stage 4 and §3.7.
--
-- WHY THIS IS A SIBLING TABLE AND NOT A COLUMN ON inbox_items
--
-- `inbox_items.book` can name exactly one book. Every uncertain decision the
-- spec sends to the inbox is a decision about a *pair*: "these two files are
-- the same work" (probable cross-post), "these two versions of one work
-- disagree about which is newer" (ambiguous §3.4 case 3). A row naming one
-- book and no partner cannot record the evidence the user has to judge, and
-- `inbox_items` is the spec's §4 table with a documented column list — adding
-- a nullable `other_book` to it would edit a spec'd table for an application
-- concept the spec never described.
--
-- So the pair lives here, keyed to the inbox row that proposes it. The inbox
-- row stays the unit the user resolves; this table is what makes the
-- resolution actionable instead of a note.
--
-- `other_book` is NOT NULL, and that is the schema's way of saying "a row
-- here is always about two books". The one-file case the inbox also holds — a
-- file the pipeline could not name, §3.7's first bullet — needs no partner and
-- therefore simply has no row in this table. A nullable `other_book` would let
-- a half-formed pair look like the legitimate one-file case, and the two are
-- resolved by completely different code paths.
--
-- `evidence` is the text the user is shown to judge the pair, and `evidence <>
-- ''` is enforced here rather than in Rust: an empty string is what a careless
-- INSERT defaults to, and it is indistinguishable from a real justification in
-- every query the UI would run. A row that says "possible duplicate" with
-- nothing to support it is a prompt the user must investigate themselves, which
-- is the exact thing this feature exists to prevent.
CREATE TABLE IF NOT EXISTS inbox_pairs (
    inbox_item INTEGER NOT NULL REFERENCES inbox_items(id) ON DELETE CASCADE,
    other_book INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    evidence    TEXT    NOT NULL CHECK (length(trim(evidence)) > 0),
    -- Set once the user acts. NULL means "not yet resolved", which is what the
    -- partial index below keys on.
    action      TEXT    CHECK (action IN ('merge','keep_separate','defer')),
    -- The format that won a merge, when the action was 'merge'. Recorded so a
    -- later "which file is active" query does not have to re-derive it from an
    -- mtime that may since have changed.
    kept_format TEXT    CHECK (kept_format IS NULL OR action = 'merge'),
    PRIMARY KEY (inbox_item, other_book)
) STRICT;

-- A pair is between two DIFFERENT books, and the schema cannot enforce that
-- itself: SQLite prohibits subqueries inside CHECK, and the comparison needs
-- one (the row's own book lives in inbox_items). `propose_pair` rejects a
-- self-pair, and the test that proves it is a mutation test in the same sense
-- as the confidence guard — see crates/lorebook-scan/src/inbox.rs.

-- The unresolved-pair lookup, which is what the inbox view lists.
CREATE INDEX IF NOT EXISTS inbox_pairs_unresolved_idx
    ON inbox_pairs (inbox_item) WHERE action IS NULL;

-- Anthology split records (spec §4 split_provenance).
CREATE TABLE IF NOT EXISTS split_provenance (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    original_book INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    split_book  INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    split_at    TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (original_book, split_book)
) STRICT;

-- Configured instances for metadata exchange (spec §3.9).
CREATE TABLE IF NOT EXISTS instance_connections (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    url           TEXT    NOT NULL UNIQUE,
    token_ref     TEXT    NOT NULL DEFAULT '',
    enabled       INTEGER NOT NULL DEFAULT 0,
    auto_send     INTEGER NOT NULL DEFAULT 0,
    auto_receive  INTEGER NOT NULL DEFAULT 0,
    last_sync_at  TEXT
) STRICT;

-- Entities received from instances.
CREATE TABLE IF NOT EXISTS canonical_entities (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    instance_id   INTEGER NOT NULL REFERENCES instance_connections(id) ON DELETE CASCADE,
    entity_type   TEXT    NOT NULL,
    canonical_name TEXT   NOT NULL,
    aliases       TEXT    NOT NULL DEFAULT '[]',
    received_at   TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    review_status TEXT    NOT NULL DEFAULT 'pending'
) STRICT;

-- book -> canonical entity links, per field, with an accept flag.
CREATE TABLE IF NOT EXISTS work_canonical_refs (
    book     INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    entity_id INTEGER NOT NULL REFERENCES canonical_entities(id) ON DELETE CASCADE,
    field    TEXT    NOT NULL,
    accepted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (book, entity_id, field)
) STRICT;

-- Outbound exchange batches (spec §3.9).
CREATE TABLE IF NOT EXISTS signal_batches (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    instance_id INTEGER NOT NULL REFERENCES instance_connections(id) ON DELETE CASCADE,
    status     TEXT    NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    sent_at    TEXT,
    response   TEXT
) STRICT;

-- Reading progress, one row per book+format+device (spec §8).
CREATE TABLE IF NOT EXISTS reading_state (
    book     INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format   TEXT    NOT NULL COLLATE NOCASE,
    device   TEXT    NOT NULL,
    cfi      TEXT    NOT NULL DEFAULT '',
    pos_frac REAL    NOT NULL DEFAULT 0.0
                    CHECK (pos_frac >= 0.0 AND pos_frac <= 1.0),
    epoch    TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (book, format, device)
) STRICT;

-- Composite-column cache. Without it, every sort on a composite column re-runs
-- the template program per row (spec §4).
CREATE TABLE IF NOT EXISTS composite_cache (
    book        INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    column_id   INTEGER NOT NULL,
    value       TEXT    NOT NULL DEFAULT '',
    computed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (book, column_id)
) STRICT;

-- Named template programs for composite columns (spec §5.2).
CREATE TABLE IF NOT EXISTS column_templates (
    name      TEXT PRIMARY KEY,
    program   TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0
) STRICT;

-- Installed plugins and their state (spec §6).
CREATE TABLE IF NOT EXISTS plugins (
    id       TEXT PRIMARY KEY,
    name     TEXT NOT NULL,
    version  TEXT NOT NULL,
    path     TEXT NOT NULL,
    enabled  INTEGER NOT NULL DEFAULT 0,
    settings TEXT NOT NULL DEFAULT '{}'
) STRICT;

-- The analytics decision, with a timestamp (spec §9).
CREATE TABLE IF NOT EXISTS privacy_consent (
    id               INTEGER PRIMARY KEY CHECK (id = 1),
    analytics_enabled INTEGER NOT NULL DEFAULT 0,
    decided_at       TEXT,
    decided_by       TEXT
) STRICT;

-- Local-first event log, drained only with consent (spec §9).
CREATE TABLE IF NOT EXISTS analytics_events (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    kind    TEXT    NOT NULL,
    book    INTEGER REFERENCES books(id) ON DELETE SET NULL,
    at      TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    payload TEXT    NOT NULL DEFAULT '{}'
) STRICT;

-- Automation chain log (spec §7).
CREATE TABLE IF NOT EXISTS actions (
    id     INTEGER PRIMARY KEY AUTOINCREMENT,
    name   TEXT NOT NULL,
    book   INTEGER REFERENCES books(id) ON DELETE SET NULL,
    ran_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    result TEXT NOT NULL DEFAULT ''
) STRICT;

-- Record the schema version this app last wrote, so a future version can tell
-- whether an additive change has been applied.
INSERT OR IGNORE INTO app_meta (key, value) VALUES ('lorebook_schema_version', '1');

-- Soft delete (R1.4): a trashed book is removed from Calibre's tables so
-- neither app lists it, while its directory waits under
-- `{library}/.lorebook-trash/` and enough metadata to rebuild the row is kept
-- here. Calibre ignores this table, so a library with trashed books is still a
-- valid Calibre library.
CREATE TABLE IF NOT EXISTS book_trash (
    trash_id   INTEGER PRIMARY KEY AUTOINCREMENT,
    book_id    INTEGER NOT NULL,
    trashed_at TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    dir        TEXT    NOT NULL DEFAULT '',
    payload    TEXT    NOT NULL
) STRICT;

-- Saved searches (R2.1): named, validated queries. Calibre's own saved
-- searches live in its GUI config, not metadata.db, so this is additive.
CREATE TABLE IF NOT EXISTS saved_searches (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL UNIQUE COLLATE NOCASE,
    query      TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
) STRICT;

-- Full-text index (R2.2). Metadata only in this slice; book text is separate.
-- `book` is UNINDEXED so it can be returned and joined without polluting the
-- term index. rowid is the Calibre book id, which makes reindexing one book a
-- delete + insert on the same rowid.
CREATE VIRTUAL TABLE IF NOT EXISTS book_fts USING fts5(
    book UNINDEXED,
    title,
    authors,
    series,
    tags,
    comments,
    publisher,
    tokenize = 'unicode61'
);

-- Column manager layout (R2.5): ordering and visibility are UI state, not
-- Calibre column metadata, so they live additively. A missing row means
-- "default position, visible".
CREATE TABLE IF NOT EXISTS column_layout (
    label     TEXT PRIMARY KEY COLLATE NOCASE,
    position  INTEGER NOT NULL DEFAULT 0,
    hidden    INTEGER NOT NULL DEFAULT 0 CHECK(hidden IN (0, 1)),
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
) STRICT;

-- Named command chains (macros). `steps` is a JSON array of
-- {"command": "...", "args": {...}} objects. They are data, not code.
CREATE TABLE IF NOT EXISTS command_chains (
    name       TEXT PRIMARY KEY COLLATE NOCASE,
    steps      TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
) STRICT;

-- Book-text full-text index (R2.2). Separate from `book_fts` because a text
-- match and a metadata match are different result shapes: metadata snippets
-- want the field, text snippets want surrounding prose. rowid = book id.
CREATE VIRTUAL TABLE IF NOT EXISTS book_text_fts USING fts5(
    book UNINDEXED,
    text,
    tokenize = 'unicode61'
);
