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
`src-tauri/src/lib.rs` registers `tauri_plugin_updater`; the header's
`updates` panel exposes check, notes, download/install, progress, and restart.
The plugin is no longer inert from the app's perspective.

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

## Published release

`v0.1.0` was published on 2026-12-05 by workflow run `47526621875`. The
`validate-release` job ran before `publish-release`; the published manifest
passes the same validator:

```
latest.json ok: 3 platforms, 14 assets
https://github.com/8ullyMaguire/lorebook/releases/latest/download/latest.json
```

The draft had 14 assets: Linux AppImage/deb/rpm, macOS app/dmg, Windows
NSIS/MSI, `latest.json`, and each updater `.sig`. A same-version `0.1.0` client
checking the endpoint should report up-to-date; an install round trip from an
older installed build remains unverified.

## Release operations

- `tauri-action` generates `latest.json` with GitHub API asset URLs
  (`api.github.com/.../releases/assets/<id>`), not only browser
  `releases/download/<tag>/<name>` URLs. The validator resolves both forms
  through the release asset list.
- `validate-release` needs `contents: write` to read a draft release through
  the API; a read-only token receives `release not found` for drafts.
- The `v0.1.0` run was started with `workflow_dispatch`; a tag push did not
  start a run during the release work. The workflow declares
  `on.push.tags: ['v*']`; verify a fresh tag triggers automatically before the
  next release.
- CI rebuilds the first-party WASM and runs the bundled host test, but it does
  not byte-compare committed `.wasm` files across runners. A source change can
  leave the committed bundle stale if the build output is not refreshed. Use a
  pinned container or a checksum manifest before treating artifact provenance
  as closed.

## Reproducibility (measured 2026-12-05)

The release binary was built twice from a clean tree with
`tools/reproducible-build.sh`: distinct target roots, fixed
`SOURCE_DATE_EPOCH`, path remapping, `--locked`, and no incremental cache.
Both builds produced the same SHA-256:

```
a=c88c073e55baf1acddd22b4368ee41105db2c15e0cc2f96ea30836403f02c1a3
b=c88c073e55baf1acddd22b4368ee41105db2c15e0cc2f96ea30836403f02c1a3
release binary is bit-reproducible
```

The gate covers the release binary only. The AppImage/installer wrapper is
produced by the Tauri bundler and is not part of this comparison. `SOURCE_DATE_EPOCH`
is the last commit timestamp; both target directories are remapped to `/target`.
The CI `reproducible` job runs the same script on tags and manual dispatches.

Pinned inputs still matter: `Cargo.lock` and `pnpm-lock.yaml` are committed, and
the release matrix uses the same Rust toolchain family. The measurement proves
the binary, not the installer, and does not replace OS code signing.

## What is not done

- **OS code signing.** The Tauri minisign key signs updater artifacts; it is
  not macOS notarisation or Windows Authenticode. Those credentials are still
  external.
- **Linux aarch64.** The matrix builds x86_64 Linux, aarch64 macOS and x86_64
  Windows. No cross-compilation or aarch64 runner.
- **A real update install round trip from an older installed build.** The UI
  and updater adapter are wired and tested; a same-version `0.1.0` app checking
  a published `0.1.0` release should report up-to-date, not install.
- **Forgejo publication.** The Forgejo host was not resolvable during this
  work; GitHub is the release host.

The key-generation blocker is closed. The remaining release chores are external
credentials or a deliberate product boundary, not defects in the update path.
