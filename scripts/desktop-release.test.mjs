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
  test(platform + " stages version-specific updater artifacts and excludes build secrets", (t) => {
    const root = mkdtempSync(join(tmpdir(), "cloudnotes-installer-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const mac = platform === "darwin";
    const dir = join(root, mac ? "macos" : "nsis");
    mkdirSync(dir);
    if (mac) {
      mkdirSync(join(root, "dmg"));
      writeFileSync(join(root, "dmg/cloudnotes.dmg"), "fixture");
    }
    const name = mac ? "CloudNotes.app.tar.gz" : "CloudNotes-setup.exe";
    writeFileSync(join(dir, name), "fixture");
    const sig = Buffer.from("trusted comment: timestamp:0\tversion:1.0.1").toString("base64");
    writeFileSync(join(dir, name + ".sig"), sig);
    const out = join(root, "release");
    const stage = (version) => stageDesktop(platform, root, out, version, env.CLOUDNOTES_UPDATE_BASE_URL);
    assert.throws(() => stage("1.0.0"), /matching signed version/);
    stage("1.0.1");
    for (const key of mac ? ["darwin-aarch64", "darwin-x86_64"] : ["windows-x86_64"]) {
      const feed = JSON.parse(readFileSync(join(out, key + ".json"), "utf8"));
      assert.equal(feed.version, "1.0.1");
      assert.equal(feed.platforms[key].signature, sig);
      assert.equal(feed.platforms[key].url, env.CLOUDNOTES_UPDATE_BASE_URL + "v1.0.1/" + name);
    }
    assert.throws(() => stage("1.0.1"), /empty staging/);
  });
}
