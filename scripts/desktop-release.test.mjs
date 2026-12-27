import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { releaseConfig, releasePreflight, stageDesktop } from "./desktop-release.mjs";

const encodedPublicKey = Buffer.concat([Buffer.from("Ed"), Buffer.alloc(40, 1)]).toString("base64");

const env = {
  CLOUDNOTES_UPDATE_BASE_URL: "https://example.org/releases/",
  CLOUDNOTES_UPDATER_PUBLIC_KEY: Buffer.from("untrusted comment: test\n" + encodedPublicKey + "\n").toString("base64"),
  WINDOWS_CERTIFICATE_THUMBPRINT: "1".repeat(40),
  APPLE_SIGNING_IDENTITY: "Developer ID Application: Example",
};

test("release preflight lists missing settings for only the current runner without logging values", () => {
  const common = ["CLOUDNOTES_UPDATE_BASE_URL", "CLOUDNOTES_UPDATER_PUBLIC_KEY", "TAURI_SIGNING_PRIVATE_KEY"];
  const platforms = {
    win32: ["WINDOWS_CERTIFICATE_THUMBPRINT", "WINDOWS_CERTIFICATE_BASE64", "WINDOWS_CERTIFICATE_PASSWORD"],
    darwin: ["APPLE_SIGNING_IDENTITY", "APPLE_TEAM_ID", "APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_ID", "APPLE_PASSWORD"],
  };
  for (const [os, settings] of Object.entries(platforms)) {
    assert.throws(() => releasePreflight(os, { HAS_TAURI_SIGNING_PRIVATE_KEY: "false" }), {
      message: "Missing desktop-release settings: " + [...common, ...settings].join(", ") + ".",
    });
    const configured = { ...env, APPLE_TEAM_ID: "Example", HAS_TAURI_SIGNING_PRIVATE_KEY: "true" };
    for (const key of settings) if (!configured[key]) configured["HAS_" + key] = "true";
    assert.deepEqual(releasePreflight(os, configured), releaseConfig(os, env));
    assert.throws(() => releasePreflight(os, { ...configured, HAS_TAURI_SIGNING_PRIVATE_KEY: "false" }),
      { message: "Missing desktop-release settings: TAURI_SIGNING_PRIVATE_KEY." });
  }
});

test("signed builds require a pinned public key and HTTPS update directory", () => {
  for (const platform of ["win32", "darwin"]) {
    const config = releaseConfig(platform, env);
    assert.equal(config.plugins.updater.requireSignedVersion, true);
    assert.equal(config.bundle.createUpdaterArtifacts, true);
    for (const base of [undefined, "do-not-log", "http://example.org/", "https://example.org/?token=x", "https://u:p@example.org/"]) {
      assert.throws(() => releaseConfig(platform, { ...env, CLOUDNOTES_UPDATE_BASE_URL: base }),
        { message: "Set CLOUDNOTES_UPDATE_BASE_URL to an HTTPS update directory ending in /" });
    }
    for (const content of ["", "untrusted comment: test", "untrusted comment: test\nAAAA"]) {
      assert.throws(() => releaseConfig(platform, {
        ...env, CLOUDNOTES_UPDATER_PUBLIC_KEY: Buffer.from(content).toString("base64"),
      }), /CLOUDNOTES_UPDATER_PUBLIC_KEY/);
    }
  }
  assert.throws(() => releaseConfig("win32", { ...env, WINDOWS_CERTIFICATE_THUMBPRINT: "" }));
  assert.throws(() => releaseConfig("darwin", { ...env, APPLE_SIGNING_IDENTITY: "-" }));
});

for (const platform of ["win32", "darwin"]) {
  const mac = platform === "darwin";
  const keys = mac ? ["darwin-aarch64", "darwin-x86_64"] : ["windows-x86_64"];
  function prepareBundle(t, prefix = "CloudNotes") {
    const root = mkdtempSync(join(tmpdir(), "cloudnotes-installer-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const dir = join(root, mac ? "macos" : "nsis");
    mkdirSync(dir);
    if (mac) {
      mkdirSync(join(root, "dmg"));
      writeFileSync(join(root, "dmg/cloudnotes.dmg"), "fixture");
    }
    const name = prefix + (mac ? ".app.tar.gz" : "-setup.exe");
    writeFileSync(join(dir, name), "fixture");
    const sig = Buffer.from("trusted comment: timestamp:0\tversion:1.0.1").toString("base64");
    writeFileSync(join(dir, name + ".sig"), sig);
    return { root, name, sig, out: join(root, "release") };
  }

  test(platform + " stages version-specific updater artifacts and excludes build secrets", (t) => {
    const { root, name, sig, out } = prepareBundle(t);
    const stage = (version) => stageDesktop(platform, root, out, version, env.CLOUDNOTES_UPDATE_BASE_URL);
    assert.throws(() => stage("1.0.0"), /matching signed version/);
    stage("1.0.1");
    for (const key of keys) {
      const feed = JSON.parse(readFileSync(join(out, key + ".json"), "utf8"));
      assert.equal(feed.version, "1.0.1");
      assert.equal(feed.platforms[key].signature, sig);
      assert.equal(feed.platforms[key].url, env.CLOUDNOTES_UPDATE_BASE_URL + "v1.0.1/" + name);
    }
    assert.throws(() => stage("1.0.1"), /empty staging/);
  });

  test(platform + " reads latest GitHub manifests and pins downloads to the signed tag", (t) => {
    const base = "https://github.com/Example-Org/CloudNotes.app/releases/latest/download/";
    const config = releaseConfig(platform, { ...env, CLOUDNOTES_UPDATE_BASE_URL: base });
    assert.deepEqual(config.plugins.updater.endpoints, [base + "{{target}}-{{arch}}.json"]);
    const { root, name, sig, out } = prepareBundle(t, "笔记 #1+50%");
    assert.throws(() => stageDesktop(platform, root, out, "1.0.1-rc.1", base), /stable version/);
    assert.throws(() => stageDesktop(platform, root, out, "1.0.2", base), /matching signed version/);
    stageDesktop(platform, root, out, "1.0.1", base);
    const expected = "https://github.com/Example-Org/CloudNotes.app/releases/download/v1.0.1/"
      + "%E7%AC%94%E8%AE%B0%20%231%2B50%25" + (mac ? ".app.tar.gz" : "-setup.exe");
    for (const key of keys) {
      const feed = JSON.parse(readFileSync(join(out, key + ".json"), "utf8"));
      assert.deepEqual(feed, { version: "1.0.1", platforms: { [key]: { signature: sig, url: expected } } });
    }
    assert.equal(readFileSync(join(out, "v1.0.1", name + ".sig"), "utf8"), sig);
  });
}

test("only a GitHub repository's exact latest release directory uses tag downloads", (t) => {
  const root = mkdtempSync(join(tmpdir(), "cloudnotes-feed-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "nsis"));
  const path = join(root, "nsis", "app #1-setup.exe");
  writeFileSync(path, "fixture");
  writeFileSync(path + ".sig", Buffer.from("trusted comment: timestamp:0\tversion:2.0.0").toString("base64"));
  const directories = [
    "https://github.com.example.org/a/b/releases/latest/download/",
    "https://github.com:8443/a/b/releases/latest/download/",
    "https://github.com/a/b/extra/releases/latest/download/",
    "https://github.com/a/b/releases/latest/download/subdir/",
    "https://github.com/a/b/releases/download/",
  ];
  for (const [index, base] of directories.entries()) {
    const out = join(root, String(index));
    stageDesktop("win32", root, out, "2.0.0", base);
    const key = "windows-x86_64";
    const feed = JSON.parse(readFileSync(join(out, key + ".json"), "utf8"));
    assert.equal(feed.platforms[key].url, base + "v2.0.0/app%20%231-setup.exe");
  }
});
