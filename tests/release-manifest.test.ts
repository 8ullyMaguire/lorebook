import assert from "node:assert/strict";
import test from "node:test";
import { validateManifest } from "../tools/validate-latest.mjs";

const tag = "v0.1.0";
const signature = "untrusted comment: signature\nRUEx";
const assets = [
  { name: "Lorebook_0.1.0_amd64.AppImage", size: 120068600 },
  { name: "Lorebook_0.1.0_amd64.AppImage.sig", size: 440 },
  { name: "Lorebook_0.1.0_aarch64.app.tar.gz", size: 22000000 },
  { name: "Lorebook_0.1.0_aarch64.app.tar.gz.sig", size: 440 },
  { name: "Lorebook_0.1.0_x64-setup.exe", size: 18000000 },
  { name: "Lorebook_0.1.0_x64-setup.exe.sig", size: 440 },
];
const manifest = {
  version: "0.1.0",
  platforms: {
    "linux-x86_64": {
      url: "https://github.com/8ullyMaguire/lorebook/releases/download/v0.1.0/Lorebook_0.1.0_amd64.AppImage",
      signature,
    },
    "darwin-aarch64": {
      url: "https://github.com/8ullyMaguire/lorebook/releases/download/v0.1.0/Lorebook_0.1.0_aarch64.app.tar.gz",
      signature,
    },
    "windows-x86_64": {
      url: "https://github.com/8ullyMaguire/lorebook/releases/download/v0.1.0/Lorebook_0.1.0_x64-setup.exe",
      signature,
    },
  },
};
const signatures = Object.fromEntries(
  assets.filter((asset) => asset.name.endsWith(".sig")).map((asset) => [asset.name, signature]),
);

function errors(overrides = {}) {
  return validateManifest(overrides.manifest ?? manifest, overrides.assets ?? assets, {
    tag,
    signatures: overrides.signatures ?? signatures,
  });
}

test("a complete release manifest is accepted", () => {
  assert.deepEqual(errors(), []);
});

test("GitHub API asset URLs resolve through the release asset list", () => {
  const apiAssets = assets.map((asset, index) => ({
    ...asset,
    apiUrl: `https://api.github.com/repos/8ullyMaguire/lorebook/releases/assets/${1000 + index}`,
  }));
  const byName = new Map(apiAssets.map((asset) => [asset.name, asset.apiUrl]));
  const apiManifest = {
    ...manifest,
    platforms: Object.fromEntries(
      Object.entries(manifest.platforms).map(([platform, entry]) => [
        platform,
        { ...entry, url: byName.get(entry.url.split("/").at(-1)) },
      ]),
    ),
  };
  assert.deepEqual(errors({ manifest: apiManifest, assets: apiAssets }), []);
});

test("an API asset URL that is not in the release is refused", () => {
  const apiAssets = assets.map((asset, index) => ({
    ...asset,
    apiUrl: `https://api.github.com/repos/8ullyMaguire/lorebook/releases/assets/${1000 + index}`,
  }));
  const apiManifest = {
    ...manifest,
    platforms: {
      ...manifest.platforms,
      "linux-x86_64": {
        ...manifest.platforms["linux-x86_64"],
        url: "https://api.github.com/repos/8ullyMaguire/lorebook/releases/assets/9999",
      },
    },
  };
  assert.match(errors({ manifest: apiManifest, assets: apiAssets }).join("\n"), /API asset is not in the release/);
});

test("a required platform cannot be omitted", () => {
  const platforms = { ...manifest.platforms };
  delete platforms["linux-x86_64"];
  assert.match(errors({ manifest: { ...manifest, platforms } }).join("\n"), /missing platform/);
});

test("a referenced asset must be uploaded", () => {
  const withoutAsset = assets.filter((asset) => asset.name !== "Lorebook_0.1.0_amd64.AppImage");
  assert.match(errors({ assets: withoutAsset }).join("\n"), /referenced asset is not uploaded/);
});

test("a signature asset must be uploaded", () => {
  const withoutSignature = assets.filter(
    (asset) => asset.name !== "Lorebook_0.1.0_amd64.AppImage.sig",
  );
  assert.match(errors({ assets: withoutSignature }).join("\n"), /signature asset is not uploaded/);
});

test("the manifest signature must equal the uploaded signature", () => {
  assert.match(
    errors({ signatures: { ...signatures, "Lorebook_0.1.0_amd64.AppImage.sig": "different" } }).join(
      "\n",
    ),
    /manifest signature differs/,
  );
});

test("the version must match the tag and empty assets are refused", () => {
  const empty = assets.map((asset) =>
    asset.name === "Lorebook_0.1.0_amd64.AppImage" ? { ...asset, size: 0 } : asset,
  );
  const result = errors({ manifest: { ...manifest, version: "0.2.0" }, assets: empty });
  assert.match(result.join("\n"), /does not match tag/);
  assert.match(result.join("\n"), /referenced asset is empty/);
});

test("a release URL for another tag is refused", () => {
  const wrong = {
    ...manifest,
    platforms: {
      ...manifest.platforms,
      "linux-x86_64": {
        ...manifest.platforms["linux-x86_64"],
        url: manifest.platforms["linux-x86_64"].url.replace("/v0.1.0/", "/v0.0.9/"),
      },
    },
  };
  assert.match(errors({ manifest: wrong }).join("\n"), /url tag v0\.0\.9 does not match v0\.1\.0/);
});

test("an empty signature asset is refused", () => {
  const empty = assets.map((asset) =>
    asset.name === "Lorebook_0.1.0_amd64.AppImage.sig" ? { ...asset, size: 0 } : asset,
  );
  assert.match(errors({ assets: empty }).join("\n"), /signature asset is empty/);
});

test("two platforms cannot reference the same asset", () => {
  const duplicate = {
    ...manifest,
    platforms: {
      ...manifest.platforms,
      "darwin-aarch64": {
        ...manifest.platforms["darwin-aarch64"],
        url: manifest.platforms["linux-x86_64"].url,
      },
    },
  };
  assert.match(errors({ manifest: duplicate }).join("\n"), /used by more than one platform/);
});

test("a non-https URL is refused", () => {
  const http = {
    ...manifest,
    platforms: {
      ...manifest.platforms,
      "linux-x86_64": {
        ...manifest.platforms["linux-x86_64"],
        url: manifest.platforms["linux-x86_64"].url.replace("https:", "http:"),
      },
    },
  };
  assert.match(errors({ manifest: http }).join("\n"), /url is not https/);
});

test("a signature that was not downloaded is refused", () => {
  const missing = { ...signatures };
  delete missing["Lorebook_0.1.0_amd64.AppImage.sig"];
  assert.match(errors({ signatures: missing }).join("\n"), /signature file was not downloaded/);
});
