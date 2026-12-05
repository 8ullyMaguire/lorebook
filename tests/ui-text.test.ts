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
