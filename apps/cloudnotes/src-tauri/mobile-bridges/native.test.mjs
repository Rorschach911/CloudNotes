import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { prepareAndroid, prepareIos } from "./native.mjs";

test("mobile initialization is repeatable and keeps cleartext restrictions", (t) => {
  const root = mkdtempSync(join(tmpdir(), "cloudnotes-mobile-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const main = join(root, "app/src/main");
  const icons = join(root, "icons");
  const appIcon = join(root, "Assets.xcassets/AppIcon.appiconset");
  for (const folder of [main, join(icons, "android"), join(icons, "ios"), appIcon]) {
    mkdirSync(folder, { recursive: true });
  }
  const manifest = join(main, "AndroidManifest.xml");
  writeFileSync(manifest, '<manifest><application android:allowBackup="true" android:usesCleartextTraffic="false"/></manifest>');
  writeFileSync(join(icons, "ios/AppIcon.png"), "placeholder");
  writeFileSync(join(appIcon, "Contents.json"), "{}");
  prepareAndroid(root, icons);
  const first = readFileSync(manifest, "utf8");
  prepareAndroid(root, icons);
  assert.equal(readFileSync(manifest, "utf8"), first);
  assert.match(first, /android.permission.INTERNET/);
  assert.match(first, /android:allowBackup="false"/);
  assert.match(first, /android:usesCleartextTraffic="false"/);
  assert.ok(existsSync(join(main, "java/app/cloudnotes/mobile/security/CloudNotesCredentials.java")));
  prepareIos(root, icons);
  assert.ok(existsSync(join(appIcon, "AppIcon.png")));
  assert.equal(readFileSync(join(appIcon, "Contents.json"), "utf8"), "{}");
});

for (const sdk of [36, 37]) {
  test("Tauri Android local network permission for targetSdk " + sdk, (t) => {
    const root = mkdtempSync(join(tmpdir(), "cloudnotes-network-test-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const main = join(root, "app/src/main");
    const packageDir = join(main, "java/app/cloudnotes/desktop");
    const icons = join(root, "icons");
    mkdirSync(packageDir, { recursive: true });
    mkdirSync(join(icons, "android"), { recursive: true });
    const manifest = join(main, "AndroidManifest.xml");
    const activity = join(packageDir, "MainActivity.kt");
    writeFileSync(join(root, "app/build.gradle.kts"), "android {\n  defaultConfig {\n    targetSdk = " + sdk + "\n  }\n}");
    writeFileSync(manifest, '<manifest><application android:usesCleartextTraffic="${usesCleartextTraffic}"/></manifest>');
    writeFileSync(activity, "package app.cloudnotes.desktop\nclass MainActivity : TauriActivity() {\n  override fun onCreate(savedInstanceState: Bundle?) {\n    enableEdgeToEdge()\n    super.onCreate(savedInstanceState)\n  }\n}");
    prepareAndroid(root, icons);
    prepareAndroid(root, icons);
    const xml = readFileSync(manifest, "utf8");
    const kt = readFileSync(activity, "utf8");
    assert.match(kt, /enableEdgeToEdge\(\)/);
    assert.match(xml, /android:usesCleartextTraffic="\$\{usesCleartextTraffic\}"/);
    assert.equal((xml.match(/ACCESS_LOCAL_NETWORK/g) ?? []).length, sdk === 37 ? 1 : 0);
    assert.equal((kt.match(/cloudNotesNetwork\.bind/g) ?? []).length, sdk === 37 ? 1 : 0);
    const bridge = join(main, "java/app/cloudnotes/mobile/network/LocalNetworkPermission.kt");
    assert.equal(existsSync(bridge), sdk === 37);
    if (sdk === 37) {
      const code = readFileSync(bridge, "utf8");
      assert.match(code, /SDK_INT < 37/);
      assert.match(code, /!main \|\| origin/);
      assert.match(code, /message.data != "request"/);
      assert.doesNotMatch(code, /addJavascriptInterface|setOf\("\*"\)/);
    }
  });
}
