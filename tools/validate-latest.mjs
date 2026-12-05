#!/usr/bin/env node
// Validate a Tauri updater manifest against the assets of one GitHub release.
// The pure function is exported for tests; the CLI only reads files and exits.

import { readFileSync, readdirSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";

export const REQUIRED_PLATFORMS = [
  "linux-x86_64",
  "darwin-aarch64",
  "windows-x86_64",
];

function assetList(assets) {
  if (Array.isArray(assets)) return assets;
  if (assets && Array.isArray(assets.assets)) return assets.assets;
  return [];
}

function oneTrailingNewline(value) {
  if (value.endsWith("\r\n")) return value.slice(0, -2);
  if (value.endsWith("\n")) return value.slice(0, -1);
  return value;
}

function assetName(url, errors, platform, tag, byApiUrl) {
  let parsed;
  try {
    parsed = new URL(url);
  } catch {
    errors.push(`${platform}: url is not a URL: ${url}`);
    return null;
  }
  if (parsed.protocol !== "https:") {
    errors.push(`${platform}: url is not https: ${url}`);
  }
  const parts = parsed.pathname.split("/").filter(Boolean);
  if (parsed.hostname === "api.github.com") {
    const marker = parts.lastIndexOf("assets");
    const id = marker >= 0 ? parts[marker + 1] : undefined;
    const asset = id ? byApiUrl.get(id) : undefined;
    if (!asset) {
      errors.push(`${platform}: API asset is not in the release: ${url}`);
      return null;
    }
    return asset.name;
  }
  const marker = parts.indexOf("download");
  if (marker < 0 || !parts[marker + 1] || !parts[marker + 2]) {
    errors.push(`${platform}: url is not a GitHub release download: ${url}`);
    return null;
  }
  if (typeof tag === "string" && tag.length > 0 && parts[marker + 1] !== tag) {
    errors.push(`${platform}: url tag ${parts[marker + 1]} does not match ${tag}`);
  }
  return decodeURIComponent(parts.at(-1));
}

/** Validate a parsed latest.json against release assets and signature text. */
export function validateManifest(manifest, assets, options = {}) {
  const errors = [];
  const tag = options.tag;
  const signatures = options.signatures ?? {};
  const list = assetList(assets);
  const byName = new Map();
  const byApiUrl = new Map();
  const referenced = new Set();

  for (const asset of list) {
    if (!asset || typeof asset.name !== "string") {
      errors.push("asset list contains an entry without a string name");
      continue;
    }
    if (byName.has(asset.name)) errors.push(`duplicate asset: ${asset.name}`);
    if (typeof asset.apiUrl === "string") {
      const id = asset.apiUrl.split("/").filter(Boolean).at(-1);
      if (id) byApiUrl.set(id, asset);
    }
    if (asset.name.endsWith(".sig") && Number(asset.size) <= 0) {
      errors.push(`signature asset is empty: ${asset.name}`);
    }
    byName.set(asset.name, asset);
  }

  if (typeof manifest?.version !== "string" || manifest.version.length === 0) {
    errors.push("manifest version is missing");
  } else if (typeof tag === "string" && tag.length > 0) {
    const expected = tag.startsWith("v") ? tag.slice(1) : tag;
    if (manifest.version !== expected) {
      errors.push(`manifest version ${manifest.version} does not match tag ${tag}`);
    }
  }

  const platforms = manifest?.platforms;
  if (!platforms || typeof platforms !== "object" || Array.isArray(platforms)) {
    errors.push("manifest platforms is missing or is not an object");
    return errors;
  }

  for (const platform of REQUIRED_PLATFORMS) {
    const entry = platforms[platform];
    if (!entry || typeof entry !== "object") {
      errors.push(`missing platform: ${platform}`);
      continue;
    }
    if (typeof entry.url !== "string" || entry.url.length === 0) {
      errors.push(`${platform}: url is missing`);
      continue;
    }
    if (typeof entry.signature !== "string" || entry.signature.length === 0) {
      errors.push(`${platform}: signature is missing`);
    }
    const name = assetName(entry.url, errors, platform, tag, byApiUrl);
    if (!name) continue;
    if (referenced.has(name)) {
      errors.push(`${platform}: referenced asset is used by more than one platform: ${name}`);
    }
    referenced.add(name);
    const asset = byName.get(name);
    if (!asset) {
      errors.push(`${platform}: referenced asset is not uploaded: ${name}`);
      continue;
    }
    if (Number(asset.size) <= 0) {
      errors.push(`${platform}: referenced asset is empty: ${name}`);
    }
    const signatureName = `${name}.sig`;
    if (!byName.has(signatureName)) {
      errors.push(`${platform}: signature asset is not uploaded: ${signatureName}`);
    } else if (typeof entry.signature === "string") {
      const uploaded = signatures[signatureName];
      if (typeof uploaded !== "string") {
        errors.push(`${platform}: signature file was not downloaded: ${signatureName}`);
      } else if (oneTrailingNewline(uploaded) !== oneTrailingNewline(entry.signature)) {
        errors.push(`${platform}: manifest signature differs from ${signatureName}`);
      }
    }
  }
  return errors;
}

function argument(name) {
  const index = process.argv.indexOf(name);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

function main() {
  const manifestPath = argument("--manifest");
  const assetsPath = argument("--assets");
  const downloaded = argument("--downloaded");
  const tag = argument("--tag");
  if (!manifestPath || !assetsPath || !downloaded || !tag) {
    console.error(
      "usage: validate-latest.mjs --manifest FILE --assets FILE --downloaded DIR --tag TAG",
    );
    process.exit(2);
  }
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  const assets = JSON.parse(readFileSync(assetsPath, "utf8"));
  const signatures = {};
  for (const file of readdirSync(downloaded)) {
    if (file.endsWith(".sig")) {
      signatures[file] = readFileSync(join(downloaded, file), "utf8");
    }
  }
  const errors = validateManifest(manifest, assets, { tag, signatures });
  if (errors.length > 0) {
    for (const error of errors) console.error(`invalid latest.json: ${error}`);
    process.exit(1);
  }
  console.log(
    `latest.json ok: ${REQUIRED_PLATFORMS.length} platforms, ${assetList(assets).length} assets`,
  );
}

if (process.argv[1] && basename(process.argv[1]) === fileURLToPath(import.meta.url).split("/").at(-1)) {
  main();
}
