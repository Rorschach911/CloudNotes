import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { prepareAndroid, prepareIos } from "./native.mjs";
import { iosBuildArgs, verifyIosBundle } from "../../../../scripts/ios-release.mjs";
import { installIosCapture } from "./ios/project.mjs";

test("iOS production build pins the team and a numeric build number", () => {
  const args = iosBuildArgs("app-store-connect", "12", "ABCDE12345");
  assert.deepEqual(JSON.parse(args.at(-1)).bundle.iOS, { developmentTeam: "ABCDE12345", bundleVersion: "12" });
  assert.throws(() => iosBuildArgs("unknown", "12", "ABCDE12345"));
  assert.throws(() => iosBuildArgs("debugging", "0", "ABCDE12345"));
  assert.throws(() => iosBuildArgs("debugging", "12", ""));
});

test("iOS emits two isolated extensions and validates each signed App Group", (t) => {
  const root = mkdtempSync(join(tmpdir(), "cloudnotes-ios-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const config = { identifier: "org.example.notes", version: "1.2.3" };
  const team = "ABCDE12345";
  const project = "name: Notes\ntargets:\n  Notes_iOS:\n    dependencies:\n      - sdk: UIKit.framework\n    entitlements:\n      path: Notes.entitlements\n";
  writeFileSync(join(root, "project.yml"), project);
  writeFileSync(join(root, "Podfile"), "pod 'Example'\n");
  const commands = [];
  const install = () => installIosCapture(root, config, iosBuildArgs("release-testing", "42", team),
    (cmd, args, opts) => { commands.push([cmd, ...args]); assert.equal(opts.cwd, root); });
  install();
  assert.deepEqual(commands, [["xcodegen", "generate", "--spec", "CloudNotesCapture.json"], ["pod", "install"]]);
  const read = (file) => readFileSync(join(root, file), "utf8");
  const output = read("CloudNotesCapture.json");
  install();
  assert.equal(read("project.yml"), project);
  assert.equal(read("CloudNotesCapture.json"), output);
  const { targets, include } = JSON.parse(output);
  assert.equal(include, "project.yml");
  const host = targets.Notes_iOS;
  assert.deepEqual(host.dependencies, [{ target: "CloudNotesShare", embed: true }, { target: "CloudNotesWidget", embed: true }]);
  assert.ok(host.sources.includes("CloudNotesCapture/QuickCaptureIntent.swift"));
  assert.match(host.info.properties.NSFaceIDUsageDescription, /面容 ID|触控 ID/);
  for (const [key, suffix] of [["Notes_iOS",""], ["CloudNotesShare",".share"], ["CloudNotesWidget",".widget"]]) {
    const target = targets[key];
    const id = key === "Notes_iOS" ? config.identifier : target.settings.base.PRODUCT_BUNDLE_IDENTIFIER;
    const info = { ...target.info.properties, CFBundleIdentifier: id };
    const signed = { ...target.entitlements.properties, "com.apple.developer.team-identifier": target.settings.base.DEVELOPMENT_TEAM };
    verifyIosBundle(info, signed, config, "42", team, suffix);
    assert.throws(() => verifyIosBundle(info, {}, config, "42", team, suffix));
    assert.throws(() => verifyIosBundle(info, signed, config, "41", team, suffix));
    assert.throws(() => verifyIosBundle(info, signed, config, "42", "ABCDE12346", suffix));
    for (const file of target.sources) assert.ok(existsSync(join(root, file)));
  }
  const inbox = read("CloudNotesCapture/ShareInbox.swift");
  assert.match(inbox, /\.completeFileProtection/);
  assert.match(inbox, /isExcludedFromBackup = true/);
  assert.match(inbox, /count < 8/);
  assert.match(inbox, /8 \* 1024 \* 1024/);
  assert.match(read("CloudNotesCapture/QuickCaptureIntent.swift"), /openAppWhenRun: Bool = true/);
  assert.match(read("CloudNotesCapture/CaptureWidget.swift"), /Button\(intent: QuickCaptureIntent/);
  const share = read("CloudNotesCapture/ShareViewController.swift");
  assert.match(share, /loadFileRepresentation/);
  assert.doesNotMatch(share + inbox, /URLSession|UIPasteboard|openURL|evaluateJavaScript/);
});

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
  assert.ok(existsSync(join(main, "java/app/cloudnotes/mobile/security/CloudNotesBiometric.kt")));
  assert.match(first, /android.permission.USE_BIOMETRIC/);
  prepareIos(root, icons);
  assert.ok(existsSync(join(appIcon, "AppIcon.png")));
  assert.equal(readFileSync(join(appIcon, "Contents.json"), "utf8"), "{}");
});

for (const sdk of [36, 37]) {
  test("Tauri Android window insets, sharing and local network for targetSdk " + sdk, (t) => {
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
    const softInput = sdk === 36 ? ' android:windowSoftInputMode="stateHidden|adjustPan"' : "";
    writeFileSync(manifest, '<manifest><application android:usesCleartextTraffic="${usesCleartextTraffic}">' +
      '<activity android:name=".OtherActivity" android:windowSoftInputMode="adjustPan"/>' +
      '<activity android:name=".MainActivity"' + softInput + '></activity></application></manifest>');
    writeFileSync(activity, "package app.cloudnotes.desktop\nclass MainActivity : TauriActivity() {\n  override fun onCreate(savedInstanceState: Bundle?) {\n    enableEdgeToEdge()\n    super.onCreate(savedInstanceState)\n  }\n}");
    prepareAndroid(root, icons);
    const original = [manifest, activity].map((file) => readFileSync(file, "utf8"));
    prepareAndroid(root, icons);
    const xml = readFileSync(manifest, "utf8");
    const kt = readFileSync(activity, "utf8");
    assert.deepEqual([xml, kt], original);
    assert.match(kt, /enableEdgeToEdge\(\)/);
    assert.equal((kt.match(/override fun onWebViewCreate/g) ?? []).length, 1);
    assert.equal((kt.match(/app\.cloudnotes\.mobile\.layout\.SafeArea\.bind\(this\)/g) ?? []).length, 1);
    assert.equal((kt.match(/app\.cloudnotes\.mobile\.security\.CloudNotesBiometric\.bind\(this\)/g) ?? []).length, 1);
    assert.equal((xml.match(/android\.permission\.USE_BIOMETRIC/g) ?? []).length, 1);
    assert.match(xml, /android:name="\.OtherActivity" android:windowSoftInputMode="adjustPan"/);
    const launcher = xml.match(/<activity\b[^>]*android:name="\.MainActivity"[^>]*>/)[0];
    assert.equal((launcher.match(/windowSoftInputMode=/g) ?? []).length, 1);
    assert.ok(launcher.includes('android:windowSoftInputMode="' + (sdk === 36 ? 'stateHidden|' : '') + 'adjustResize"'));
    const layout = readFileSync(join(main, "java/app/cloudnotes/mobile/layout/SafeArea.kt"), "utf8");
    assert.match(layout, /android\.R\.id\.content/);
    assert.match(layout, /setOnApplyWindowInsetsListener/);
    for (const type of ["systemBars", "displayCutout", "mandatorySystemGestures", "ime"]) {
      assert.ok(layout.includes("Type." + type + "()"));
    }
    assert.match(layout, /setPadding\(safe\.left, safe\.top, safe\.right, safe\.bottom\)/);
    assert.match(layout, /WindowInsetsCompat.CONSUMED/);
    assert.match(xml, /android:usesCleartextTraffic="\$\{usesCleartextTraffic\}"/);
    assert.equal((xml.match(/ACCESS_LOCAL_NETWORK/g) ?? []).length, sdk === 37 ? 1 : 0);
    assert.equal((kt.match(/cloudNotesNetwork\.bind/g) ?? []).length, sdk === 37 ? 1 : 0);
    assert.equal((kt.match(/cloudNotesShare\.bind/g) ?? []).length, 1);
    assert.equal((kt.match(/override fun onNewIntent/g) ?? []).length, 1);
    assert.equal((xml.match(/android.intent.action.SEND/g) ?? []).length, 1);
    assert.equal((xml.match(/capture.CaptureWidget/g) ?? []).length, 1);
    const capture = readFileSync(join(main, "java/app/cloudnotes/mobile/capture/IncomingShare.kt"), "utf8");
    assert.match(capture, /!main \|\| origin/);
    assert.match(capture, /uri.scheme != "content"/);
    assert.match(capture, /FLAG_GRANT_READ_URI_PERMISSION/);
    assert.doesNotMatch(capture, /addJavascriptInterface|setOf\("\*"\)|evaluateJavascript/);
    assert.match(readFileSync(join(main, "res/xml/capture_shortcuts.xml"), "utf8"), /app.cloudnotes.QUICK_CAPTURE/);
    const gradle = readFileSync(join(root, "app/build.gradle.kts"), "utf8");
    assert.equal((gradle.match(/applicationIdSuffix = ".testing"/g) ?? []).length, 1);
    assert.equal((gradle.match(/androidx\.biometric:biometric:1\.1\.0/g) ?? []).length, 1);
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
