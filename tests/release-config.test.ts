import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const root = new URL("../", import.meta.url);
const config = JSON.parse(
  readFileSync(new URL("src-tauri/tauri.conf.json", root), "utf8"),
);
const workflow = readFileSync(
  new URL(".github/workflows/ci.yml", root),
  "utf8",
);

test("updater artifacts and endpoint are configured", () => {
  assert.equal(config.bundle.createUpdaterArtifacts, true);
  assert.equal(config.plugins.updater.endpoints.length, 1);
  assert.equal(
    config.plugins.updater.endpoints[0],
    "https://github.com/8ullyMaguire/lorebook/releases/latest/download/latest.json",
  );
  const publicKey = Buffer.from(config.plugins.updater.pubkey, "base64").toString(
    "utf8",
  );
  assert.match(publicKey, /^untrusted comment: minisign public key:/);
});

test("release workflow uses the signing secrets", () => {
  assert.match(workflow, /tauri-apps\/tauri-action@v1/);
  assert.match(workflow, /TAURI_SIGNING_PRIVATE_KEY:/);
  assert.match(workflow, /TAURI_SIGNING_PRIVATE_KEY_PASSWORD:/);
  assert.match(workflow, /contents: write/);
});
