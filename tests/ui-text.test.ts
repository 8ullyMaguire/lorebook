import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

// `\u2026` is only an escape inside a JavaScript string. In Svelte markup it
// renders as five literal characters, which the live Xvfb check caught in the
// welcome buttons. Keep user-visible copy as characters so markup and script
// text behave the same.
test('svelte markup does not render unicode escapes literally', () => {
  const source = readFileSync(new URL('../ui/src/routes/+page.svelte', import.meta.url), 'utf8');
  const hits = [...source.matchAll(/\\u[0-9a-fA-F]{4}/g)].map((match) => match[0]);
  assert.deepEqual(hits, []);
});

test('plugin panel is wired to the lifecycle commands', () => {
  const page = readFileSync(new URL('../ui/src/routes/+page.svelte', import.meta.url), 'utf8');
  const api = readFileSync(new URL('../ui/src/lib/api.ts', import.meta.url), 'utf8');
  for (const command of ['install_bundled', 'plugins.reload', 'plugins.uninstall']) {
    assert.ok(api.includes(command), `missing plugin command: ${command}`);
  }
  assert.ok(page.includes('installBundled'), 'the panel must offer bundled installation');
  assert.ok(page.includes('plugin.active'), 'the panel must show activation state');
});
