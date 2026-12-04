# 10k-book performance baseline

Measured 2026-12-04 on CachyOS, AMD Ryzen 7 5700G (8C/16T), rustc 1.99.0,
debug test profile (no `--release`), tmpfs scratch directory.

Command:

```
CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook \
  cargo test -p lorebook-calibre --test performance -- --ignored --nocapture
```

Fixture: 10,000 books, each with one author (100 distinct authors), inserted
through the public `insert_book`/`ensure_author`/`link_author` path inside one
transaction. No tags, series or data rows.

| Measurement | Result |
|---|---:|
| Insert 10,000 books + author links | 2,380 ms (0.238 ms/book) |
| Cold open (schema check + additive tables) | 2 ms |
| Warm page, 100 books, offset 0 (best of 5) | 1 ms |
| Warm page, 100 books, offset 0 (worst of 5) | 1 ms |
| Deep page, 100 books, offset 9,900 | 74 ms |

Decision rule fixed before the run: warm paging at offset 0 must stay under
1,000 ms and cold open under 5,000 ms. These are regression gates with two
orders of magnitude of headroom, not performance targets; the measured values
are the baseline. The deep-offset page shows SQLite's `LIMIT/OFFSET` cost and
is the number to watch when keyset paging lands.

The gate is executable: setting `WARM_PAGE_GATE_MS` to 0 makes the test fail
with `warm paging regressed: worst 1 ms >= 0 ms`, then restored.
