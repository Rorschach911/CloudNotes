import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { releaseConfig, stageDesktop } from "./desktop-release.mjs";

const env = {
  CLOUDNOTES_UPDATE_BASE_URL: "https://example.org/releases/",
  CLOUDNOTES_UPDATER_PUBLIC_KEY: Buffer.from("untrusted comment: test").toString("base64"),
  WINDOWS_CERTIFICATE_THUMBPRINT: "1".repeat(40),
  APPLE_SIGNING_IDENTITY: "Developer ID Application: Example",
};

test("signed builds require a pinned public key and HTTPS update directory", () => {
  for (const platform of ["win32", "darwin"]) {
    const config = releaseConfig(platform, env);
    assert.equal(config.plugins.updater.requireSignedVersion, true);
    assert.equal(config.bundle.createUpdaterArtifacts, true);
    for (const base of ["http://example.org/", "https://example.org/?token=x", "https://u:p@example.org/"]) {
      assert.throws(() => releaseConfig(platform, { ...env, CLOUDNOTES_UPDATE_BASE_URL: base }));
    }
    assert.throws(() => releaseConfig(platform, { ...env, CLOUDNOTES_UPDATER_PUBLIC_KEY: "" }));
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
