import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, X509Certificate } from "node:crypto";
import { rootCertificates } from "node:tls";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { build, options, checkApk, releasePreflight, releaseVersion } from "./android-apk.mjs";

const metadata = "package: name='app.cloudnotes.desktop' versionCode='1000' versionName='0.1.0'\nuses-permission: name='android.permission.INTERNET'";
const files = "lib/arm64-v8a/libcloudnotes_tauri_lib.so\nlib/x86_64/libcloudnotes_tauri_lib.so\n";
// Public certificate fixtures only. No private signing keys are needed for unit tests.
const debugCert = `-----BEGIN CERTIFICATE-----
MIIBwzCCAWmgAwIBAgIUQ5rcg0GNPJ6yQ+JzbsU1KQpo9/gwCgYIKoZIzj0EAwIw
NzELMAkGA1UEBhMCVVMxEDAOBgNVBAoMB0FuZHJvaWQxFjAUBgNVBAMMDUFuZHJv
aWQgRGVidWcwHhcNMjYxMjI2MTcxNTAwWhcNMjYxMjMxMTcxNTAwWjA3MQswCQYD
VQQGEwJVUzEQMA4GA1UECgwHQW5kcm9pZDEWMBQGA1UEAwwNQW5kcm9pZCBEZWJ1
ZzBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABCMGttk4nrt9pHGZcSZbzRHkJaMP
3OBjNbdP+QS75poZEkMoCkml5+b6jUBCsdpwoDc0RW637/EGcukKaSdHHLijUzBR
MB0GA1UdDgQWBBRgBbpEOJPelQ2gi5k1RlnqCo6KrjAfBgNVHSMEGDAWgBRgBbpE
OJPelQ2gi5k1RlnqCo6KrjAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMCA0gA
MEUCIFJIdwO+vXWJrEoW6v5o4ATbBRSKEIfcSUjB00Tx7bzUAiEA1UrUDT+2Nqpv
ERaeDy9vQRgwmHOylTmMRf/SjExVqek=
-----END CERTIFICATE-----`;
const releaseCert = rootCertificates[0];

function setup(t, mode = "debug") {
  const root = mkdtempSync(join(tmpdir(), "cloudnotes-apk-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  function write(path, contents = "") {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, contents);
  }
  const tauri = join(root, "apps/cloudnotes/src-tauri");
  write(join(tauri, "tauri.conf.json"), JSON.stringify({ version: "0.1.0", identifier: "app.cloudnotes.desktop" }));
  const apk = join(tauri, "gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk");
  const env = {
    ANDROID_PREVIOUS_VERSION_CODE: "999", ANDROID_SIGNER_SHA256: new X509Certificate(releaseCert).fingerprint256,
    JAVA_HOME: root, ANDROID_HOME: root, NDK_HOME: root,
    ANDROID_KEYSTORE_BASE64: Buffer.from("test-store").toString("base64"),
    ANDROID_KEY_ALIAS: "test-alias", ANDROID_KEYSTORE_PASSWORD: "fake-store-pass", ANDROID_KEY_PASSWORD: "fake-entry-pass",
  };
  const ext = process.platform === "win32" ? ".exe" : "";
  for (const name of ["java", "jar", "keytool"]) write(join(root, "bin", name + ext));
  mkdirSync(join(root, "toolchains/llvm"), { recursive: true });
  for (const name of ["zipalign" + ext, "aapt" + ext, "lib/apksigner.jar"]) write(join(root, "build-tools/37.0.0", name));
  const opts = options(["--mode", mode, "--targets", "aarch64,x86_64", "--out-dir", join(root, "export")]);
  let generated = false;
  let store;
  function run(tool, args, child) {
    const cmd = basename(tool, ext);
    assert.ok(!Object.keys(child).some((k) => k.startsWith("ANDROID_KEY")));
    for (const pass of [env.ANDROID_KEYSTORE_PASSWORD, env.ANDROID_KEY_PASSWORD]) assert.ok(!args.includes(pass));
    if (tool === process.execPath) {
      assert.match(args[0], /native\.mjs$/);
      assert.deepEqual(args.slice(1, 3), ["android", "build"]);
      assert.deepEqual(args.slice(-4), ["--apk", "--target", "aarch64", "x86_64"]);
      assert.equal(JSON.parse(args[args.indexOf("--config") + 1]).build.devUrl, null);
      assert.equal(JSON.parse(args[args.indexOf("--config") + 1]).bundle.android.versionCode, 1000);
      assert.equal(child.CLOUDNOTES_TEST_APK, mode === "debug" ? "1" : "0");
      assert.ok(!args.includes("--debug"));
      assert.equal(child.CN_STORE_PASS, undefined);
      write(apk, "unsigned");
    }
    if (cmd === "keytool") {
      if (args[0] === "-exportcert") {
        assert.ok(args.includes("-rfc"));
        assert.equal(args[args.indexOf("-keystore") + 1], store);
        return generated ? debugCert : releaseCert;
      }
      assert.equal(mode, "debug");
      generated = true;
      write(args[args.indexOf("-keystore") + 1], "test-key");
    }
    if (cmd === "java" && args[2] === "sign") {
      store = args[args.indexOf("--ks") + 1];
      assert.equal(readFileSync(store, "utf8"), mode === "debug" ? "test-key" : "test-store");
      if (mode === "release") {
        assert.equal(child.CN_STORE_PASS, env.ANDROID_KEYSTORE_PASSWORD);
        assert.equal(child.CN_KEY_PASS, env.ANDROID_KEY_PASSWORD);
        if (process.platform !== "win32" && env.ANDROID_KEYSTORE_BASE64) assert.equal(statSync(store).mode & 0o077, 0);
      }
      write(args[args.indexOf("--out") + 1], "signed");
    }
    if (cmd === "java" && args[2] === "verify") {
      assert.ok(args.includes("--print-certs-pem"));
      return "Signer information\r\n" + (generated ? debugCert : releaseCert).replaceAll("\n", "\r\n");
    }
    if (cmd === "aapt") return mode === "debug" ? metadata.replace("desktop", "desktop.testing") : metadata;
    if (cmd === "jar") return files;
  }
  return { root, env, apk, opts, run, store: () => store };
}

test("defaults to ARM64 and rejects ambiguous modes and targets", () => {
  assert.deepEqual(options([]).targets, ["aarch64"]);
  assert.equal(options([]).mode, "release");
  for (const targets of ["", "aarch64,aarch64", "x86", "../file", "aarch64,"]) {
    assert.throws(() => options(["--targets", targets]));
  }
  assert.throws(() => options(["--mode", "production"]));
  assert.throws(() => options(["--password", "no"]));
});

for (const mode of ["debug", "release"]) {
  test(mode + " exports only the signed universal APK and its checksum", (t) => {
    const { root, env, apk, opts, run, store } = setup(t, mode);
    const result = build(opts, env, root, run);
    const name = basename(result);
    assert.deepEqual(readdirSync(opts.out).sort(), [name, name + ".sha256"]);
    assert.equal(readFileSync(result, "utf8"), "signed");
    assert.equal(readFileSync(result + ".sha256", "utf8"), createHash("sha256").update("signed").digest("hex") + "  " + name + "\n");
    assert.ok(!existsSync(apk) && !existsSync(store()));
  });
}

test("a user-provided keystore is retained, conflicting sources are rejected", (t) => {
  const { root, env, opts, run } = setup(t, "release");
  env.ANDROID_KEYSTORE_PATH = join(root, "test.keystore");
  writeFileSync(env.ANDROID_KEYSTORE_PATH, "test-store");
  assert.throws(() => build(opts, env, root, run), /exactly one/);
  delete env.ANDROID_KEYSTORE_BASE64;
  build(opts, env, root, run);
  assert.equal(readFileSync(env.ANDROID_KEYSTORE_PATH, "utf8"), "test-store");
});

test("release rejects missing credentials and invalid encoded data before building", (t) => {
  const { root, opts, env } = setup(t, "release");
  assert.throws(() => build(opts, {}, root, assert.fail), /Release requires/);
  env.ANDROID_KEYSTORE_BASE64 = "#not-base64";
  assert.throws(() => build(opts, env, root, assert.fail), /Invalid ANDROID_KEYSTORE_BASE64/);
});

const releaseFlags = {
  HAS_ANDROID_KEYSTORE_BASE64: "true",
  HAS_ANDROID_KEY_ALIAS: "true",
  HAS_ANDROID_KEYSTORE_PASSWORD: "true",
  HAS_ANDROID_SIGNER_SHA256: "true",
  HAS_ANDROID_PREVIOUS_VERSION_CODE: "true",
};

test("release preflight reports all missing settings by name without exposing values", () => {
  assert.throws(() => releasePreflight({ HAS_ANDROID_KEY_ALIAS: "false", NEXT_CODE: "DO_NOT_LOG" }), {
    message: "Missing android-release settings: ANDROID_KEYSTORE_BASE64, ANDROID_KEY_ALIAS, ANDROID_KEYSTORE_PASSWORD, ANDROID_SIGNER_SHA256, ANDROID_PREVIOUS_VERSION_CODE.",
  });
  assert.throws(() => releasePreflight({ ...releaseFlags, HAS_ANDROID_KEY_ALIAS: "false", HAS_ANDROID_SIGNER_SHA256: "false" }), {
    message: "Missing android-release settings: ANDROID_KEY_ALIAS, ANDROID_SIGNER_SHA256.",
  });
});

test("release preflight resolves an empty dispatch input using the same version as the build", (t) => {
  const { root } = setup(t, "release");
  assert.equal(releasePreflight({ ...releaseFlags, NEXT_CODE: "" }, root), 1000);
  writeFileSync(join(root, "apps/cloudnotes/src-tauri/tauri.conf.json"),
    JSON.stringify({ identifier: "app.cloudnotes.desktop", version: "0.1.0", bundle: { android: { versionCode: 1010 } } }));
  assert.equal(releasePreflight(releaseFlags, root), 1010);
  assert.equal(releasePreflight({ ...releaseFlags, NEXT_CODE: "1011" }, root), 1011);
  for (const value of ["0", "abc", "1000\nversion_code=1011"]) {
    assert.throws(() => releasePreflight({ ...releaseFlags, NEXT_CODE: value }, root), /Invalid Android versionCode/);
  }
});

test("release upgrades 1003 even if the previous version variable is stale", (t) => {
  const latest = { ...releaseFlags, ANDROID_PREVIOUS_VERSION_CODE: "1003" };
  assert.equal(releasePreflight(latest), 2000);
  assert.equal(releasePreflight({ ...latest, ANDROID_PREVIOUS_VERSION_CODE: "1002" }), 2000);
  assert.equal(releasePreflight({ ...latest, ANDROID_PREVIOUS_VERSION_CODE: "2000" }), 2001);
  assert.throws(() => releasePreflight({ ...latest, NEXT_CODE: "1003" }), /increase/);
  assert.throws(() => releasePreflight({ ...latest, ANDROID_PREVIOUS_VERSION_CODE: "1002", NEXT_CODE: "1003" }), /below/);
  const { root, opts, env } = setup(t, "release");
  for (const key of ["ANDROID_PREVIOUS_VERSION_CODE", "ANDROID_SIGNER_SHA256"]) {
    assert.throws(() => build(opts, { ...env, [key]: "" }, root, assert.fail), /upgrade checks/);
  }
  writeFileSync(join(root, "apps/cloudnotes/src-tauri/tauri.conf.json"),
    JSON.stringify({ version: "0.1.0", identifier: "app.cloudnotes.desktop.testing" }));
  assert.throws(() => releasePreflight(latest, root), /application ID/);
});

test("rejects stale outputs and never exports an unverified APK", (t) => {
  const { root, opts, apk, env, run, store } = setup(t, "release");
  mkdirSync(dirname(apk), { recursive: true });
  writeFileSync(apk, "stale");
  assert.throws(() => build(opts, env, root, () => {}), /newly built/);
  assert.equal(readFileSync(apk, "utf8"), "stale");
  assert.throws(() => build(opts, env, root, (tool, args, child) => {
    if (args[2] === "verify") throw new Error("verification failed");
    return run(tool, args, child);
  }), /verification failed/);
  assert.ok(!existsSync(apk) && !existsSync(store()) && !existsSync(opts.out));
});

test("checks identity, permission, signing mode and all requested native libraries", () => {
  const opts = options(["--mode", "release", "--targets", "aarch64,x86_64"]);
  const valid = { metadata, files, certificates: releaseCert, expectedCertificate: releaseCert };
  checkApk(valid, opts, "app.cloudnotes.desktop");
  assert.throws(() => checkApk({ ...valid, metadata: metadata.replace("desktop", "desktop.testing") },
    opts, "app.cloudnotes.desktop.testing"), /application ID/);
  for (const change of [
    { metadata: metadata.replace("desktop", "other") },
    { metadata: metadata.replace("INTERNET", "NO") },
    { metadata: metadata + "\napplication-debuggable" },
    { files: "lib/arm64-v8a/libcloudnotes_tauri_lib.so" },
    { certificates: debugCert, expectedCertificate: debugCert },
    { certificates: rootCertificates[1] },
    { certificates: releaseCert + "\n" + debugCert },
    { certificates: "Signer #1 certificate SHA-256 digest: " + "0".repeat(64) },
    { certificates: "" },
  ]) assert.throws(() => checkApk({ ...valid, ...change }, opts, "app.cloudnotes.desktop"));
});

test("release codes must increase and fit Android's supported range", () => {
  assert.equal(releaseVersion("1.2.3", undefined, "1002002"), 1002003);
  assert.equal(releaseVersion("0.1.0", "1400", "1399"), 1400);
  for (const value of ["", "01", "0", "3.5", "-1", "1e3", "2100000001"]) {
    assert.throws(() => releaseVersion("0.1.0", value));
  }
  assert.throws(() => releaseVersion("0.1.0", undefined, "1000"));
  assert.throws(() => releaseVersion("0.1.0", "999", "1000"));
});

test("release fails closed on signer rotation or incorrect packaged version", (t) => {
  const { opts, env, root, run } = setup(t, "release");
  env.ANDROID_PREVIOUS_VERSION_CODE = "999";
  env.ANDROID_SIGNER_SHA256 = new X509Certificate(rootCertificates[1]).fingerprint256;
  assert.throws(() => build(opts, env, root, run), /pinned/);
  assert.ok(!existsSync(opts.out));
  env.ANDROID_SIGNER_SHA256 = new X509Certificate(releaseCert).fingerprint256;
  assert.throws(() => build(opts, env, root, (tool, args, child) =>
    args[0] === "dump" ? metadata.replace("1000", "999") : run(tool, args, child)), /version/);
  assert.ok(!existsSync(opts.out));
  build(opts, env, root, run);
});
