# Distribution

## Signed updater path (2026-12-05)

The Tauri updater key was generated on this host:

```
~/.tauri/lorebook.key           # private key, mode 600, never commit
~/.tauri/lorebook.key.pub       # public key, committed in tauri.conf.json
~/.tauri/lorebook.key.password  # password, mode 600, never commit
```

The public key is in `src-tauri/tauri.conf.json` under `plugins.updater.pubkey`;
the endpoint is the GitHub latest-release manifest:

```
https://github.com/8ullyMaguire/lorebook/releases/latest/download/latest.json
```

The GitHub repository has the matching build secrets:

```
gh secret set TAURI_SIGNING_PRIVATE_KEY --repo 8ullyMaguire/lorebook < ~/.tauri/lorebook.key
gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD --repo 8ullyMaguire/lorebook < ~/.tauri/lorebook.key.password
```

`src-tauri/tauri.conf.json` sets `bundle.createUpdaterArtifacts` to `true`.
`src-tauri/src/lib.rs` registers `tauri_plugin_updater`; the app can therefore
use the updater, although no in-app "check for updates" control exists yet.

The release job uses `tauri-apps/tauri-action@v1` with the two signing secrets.
It builds the matrix, uploads the installers and `.sig` files, generates
`latest.json`, and creates a **draft** GitHub release. Publishing that draft is
what makes `releases/latest/download/latest.json` live; a draft is not served by
the `latest` redirect.

Local proof of the signing key and a signed Linux bundle:

```
$ cargo tauri signer sign -f ~/.tauri/lorebook.key \
    -p "$(cat ~/.tauri/lorebook.key.password)" /tmp/lorebook-sign-smoke.txt
Your file was signed successfully
$ cargo tauri build --bundles appimage --config src-tauri/tauri.conf.json
Finished 1 bundle at: .../Lorebook_0.1.0_amd64.AppImage (114.51 MiB)
Finished 1 updater signature at: .../Lorebook_0.1.0_amd64.AppImage.sig
```

`cargo tauri build --no-bundle` also succeeds, which checks the frontend embed
and the updater plugin configuration without producing installers.

## What is reproducible today

- `crates/` and `src-tauri/` build with the pinned `rust-version` (1.98) and
  committed `Cargo.lock`.
- `ui/pnpm-lock.yaml` is committed and the UI builds with
  `node node_modules/vite/bin/vite.js build` (or `pnpm --dir ui build` on this
  host).
- `.github/workflows/ci.yml` runs fmt, clippy, the full Rust suite and the UI
  check/build on Linux, macOS and Windows for every push and pull request.
- The release job signs updater artifacts and generates the update manifest.

Local proof of a release binary:

```
CARGO_TARGET_DIR=/home/alvaro/.cargo-target/lorebook \
  cargo build --release -p lorebook
```

Measured locally on 2026-12-04: 2m 03s, release binary at
`/home/alvaro/.cargo-target/lorebook/release/lorebook`.

The Tauri CLI is installed at `~/.local/share/cargo/bin/cargo-tauri`
(`cargo install tauri-cli --version "^2" --locked`, 2m 58s). The 2026-12-05
signed AppImage build used the same `CARGO_TARGET_DIR` and completed with one
bundle and one updater signature.

## What is not done

- **OS code signing.** The Tauri minisign key signs updater artifacts; it is
  not macOS notarisation or Windows Authenticode. Those credentials are still
  external.
- **First published release.** The CI path is wired but no tagged draft has
  been published yet, so the `latest.json` endpoint has nothing behind it.
- **In-app update UI.** The updater plugin is registered but no command or
  button calls `check()`. That is a small follow-up, not a signing blocker.
- **Reproducible-build check.** `Cargo.lock` and `pnpm-lock.yaml` pin inputs,
  but no rebuild-and-compare gate runs. Absolute paths and build timestamps in
  the binary are not normalised.
- **Linux aarch64.** The matrix builds x86_64 Linux, aarch64 macOS and x86_64
  Windows. No cross-compilation or aarch64 runner.

The key-generation blocker is closed. The remaining release chores need a
published tag, OS credentials, or a reproducibility design; they are not code
defects in the current update path.
