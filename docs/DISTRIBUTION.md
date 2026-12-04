# Distribution

## What is reproducible today

- `crates/` and `src-tauri/` build with the pinned `rust-version` (1.98) and
  committed `Cargo.lock`.
- `ui/pnpm-lock.yaml` is committed and the UI builds with
  `node node_modules/vite/bin/vite.js build` (the `pnpm` script exists, such
  as it is).
- `.github/workflows/ci.yml` runs fmt, clippy, the full Rust suite and the UI
  check/build on Linux, macOS and Windows for every push and pull request.

Local proof of a release binary:

```
CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook \
  cargo build --release -p lorebook
```

Measured locally on 2026-12-04: 2m 03s, release binary at
`/home/alvaro/.cargo-target/lorebook/release/lorebook`.

Tauri bundle locally needs the CLI, which is not installed on this host:

```
cargo install tauri-cli --version "^2" --locked
CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook \
  cargo tauri build --no-bundle --config src-tauri/tauri.conf.json
```

`--no-bundle` proves the release binary and the embedded frontend; it does not
produce an installer. The CI release job installs the CLI the same way.

## What is not done

- **Signing.** macOS notarisation, Windows Authenticode and Linux repository
  signing all need credentials this host does not have. The release job uploads
  unsigned bundles as artifacts only.
- **Updater.** Tauri's updater needs a signing keypair and a release endpoint;
  neither exists yet. The release job therefore does not publish an update
  manifest.
- **Reproducible-build check.** `Cargo.lock` and `pnpm-lock.yaml` pin inputs,
  but no rebuild-and-compare gate runs. Absolute paths and build timestamps in
  the binary are not normalised.
- **Linux aarch64.** The matrix builds x86_64 Linux, aarch64 macOS and x86_64
  Windows. No cross-compilation or aarch64 runner.

These are distribution chores with an external dependency (credentials or
runners), not code defects. The command that proves the blocker on this host:

```
$ ls ~/.tauri/lorebook.key
ls: cannot access '/home/alvaro/.tauri/lorebook.key': No such file or directory
```
