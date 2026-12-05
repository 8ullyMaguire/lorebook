# Calibre plugin statistics evidence

Retrieved: 2026-12-05

Sources:

- <https://plugins.calibre-ebook.com/stats.html>
- <https://plugins.calibre-ebook.com/index.json> — the server returned HTML;
  the local file is therefore named `index.html`.

Files:

| File | Contents | SHA-256 |
|---|---|---|
| `stats.html` | official download-count table | `7b21bdd9d3d3fb30228339a7c5077187f9f2b95eddc5ecea2a3bf566afa81048` |
| `index.html` | official plugin index and descriptions | `6ed7fba7358e831fb03a574132e6c402f33a9fbca0e1a21b2e7319cda6530979` |

The source does not state a licence. These files are retained as dated evidence
for the plugin-selection decision; no source code or plugin implementation is
copied from them.

The download totals are a popularity proxy, not active installs, retention, or
user satisfaction. The Lorebook plugin list in
`docs/spec/2026-12-05-release-plugin-ecosystem.md` uses the counts only to
choose jobs to reimplement cleanly.

What does not transfer:

- Calibre's Python plugin API and binary plugin compatibility.
- Device, DRM, store, lending, news, and external-account integrations.
- Any plugin's source code, UI, names, or licence terms.
