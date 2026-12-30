// Run from any directory with Node 22. All platform workspaces remain local.
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { installIosCapture } from "./ios/project.mjs";

const script = fileURLToPath(import.meta.url);
const tauriRoot = resolve(dirname(script), "..");
const run = (...args) => {
  const cli = createRequire(import.meta.url).resolve("@tauri-apps/cli/tauri.js");
  const result = spawnSync(process.execPath, [cli, ...args], { cwd: dirname(tauriRoot), stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error("Tauri " + args[0] + " failed");
};

function mainActivity(main) {
  const paths = readdirSync(main, { recursive: true }).filter((name) => /(^|[\\/])MainActivity\.kt$/.test(name));
  if (paths.length !== 1) throw new Error("Expected one generated MainActivity.kt");
  return join(main, paths[0]);
}

function installSafeArea(main, xml) {
  if (!/<activity\b/.test(xml)) return xml;
  const path = mainActivity(main);
  const activity = readFileSync(path, "utf8");
  const hook = "super.onWebViewCreate(webView)";
  const bind = "app.cloudnotes.mobile.layout.SafeArea.bind(this)";
  if (!activity.includes(hook)) throw new Error("Missing WebView hook for Android window insets");
  if (!activity.includes(bind)) writeFileSync(path, activity.replace(hook, hook + "\n    " + bind));
  const layout = join(main, "java/app/cloudnotes/mobile/layout");
  mkdirSync(layout, { recursive: true });
  cpSync(join(dirname(script), "android/SafeArea.kt"), join(layout, "SafeArea.kt"));

  // adjustResize lets older Android versions report keyboard insets. Keep
  // the activity's initial keyboard visibility and leave other activities alone.
  const launcher = /<activity\b[^>]*android:name="(?:app\.cloudnotes\.desktop)?\.MainActivity"[^>]*>/;
  if (!launcher.test(xml)) throw new Error("Missing launcher activity for Android window insets");
  return xml.replace(launcher, (tag) => {
    const mode = /android:windowSoftInputMode="([^"]*)"/;
    if (!mode.test(tag)) return tag.replace("<activity", '<activity android:windowSoftInputMode="adjustResize"');
    return tag.replace(mode, (_, flags) => {
      const state = flags.split("|").map((flag) => flag.trim()).filter((flag) => flag && !flag.startsWith("adjust"));
      return 'android:windowSoftInputMode="' + [...state, "adjustResize"].join("|") + '"';
    });
  });
}

function installLocalNetwork(root, main, xml) {
  const gradle = join(root, "app/build.gradle.kts");
  if (!existsSync(gradle)) return xml;
  // Tauri 2.13.1 generates a literal targetSdk and includes AndroidX WebKit.
  // Android explicitly forbids requesting this permission for targetSdk < 37.
  const source = readFileSync(gradle, "utf8");
  const target = source.match(/^\s*targetSdk\s*=\s*(\d+)\b/m);
  if (!target || Number(target[1]) < 37) return xml;
  const path = mainActivity(main);
  const activity = readFileSync(path, "utf8");
  const declaration = /class\s+MainActivity\s*:\s*TauriActivity\(\)\s*\{/;
  if (!activity.includes("cloudNotesNetwork.bind(webView)")) {
    if (!declaration.test(activity) || /fun\s+onWebViewCreate\s*\(/.test(activity)) {
      throw new Error("Unexpected MainActivity.kt. Integrate the CloudNotes local network hook before building.");
    }
    writeFileSync(path, activity.replace(declaration, `$&
  private val cloudNotesNetwork = app.cloudnotes.mobile.network.LocalNetworkPermission(this)

  override fun onWebViewCreate(webView: android.webkit.WebView) {
    super.onWebViewCreate(webView)
    cloudNotesNetwork.bind(webView)
  }
`));
  }
  const network = join(main, "java/app/cloudnotes/mobile/network");
  mkdirSync(network, { recursive: true });
  cpSync(join(dirname(script), "android/LocalNetworkPermission.kt"), join(network, "LocalNetworkPermission.kt"));
  return /<uses-permission\b[^>]*android:name="android.permission.ACCESS_LOCAL_NETWORK"/.test(xml)
    ? xml : xml.replace(/<application\b/, '<uses-permission android:name="android.permission.ACCESS_LOCAL_NETWORK"/>\n    <application');
}

function installCapture(root, main, xml) {
  const gradle = join(root, "app/build.gradle.kts");
  if (!existsSync(gradle)) return xml;
  const source = readFileSync(gradle, "utf8");
  if (!source.includes("CLOUDNOTES_TEST_APK")) {
    writeFileSync(gradle, source + `
// The standalone test APK is release-optimized but never shares production app data.
if (System.getenv("CLOUDNOTES_TEST_APK") == "1") {
    android.buildTypes.getByName("release").applicationIdSuffix = ".testing"
}
`);
  }
  if (!/<activity\b/.test(xml)) return xml;
  const path = mainActivity(main);
  const activity = readFileSync(path, "utf8");
  if (!activity.includes("cloudNotesShare.bind(webView)")) {
    const declaration = /class\s+MainActivity\s*:\s*TauriActivity\(\)\s*\{/;
    if (!declaration.test(activity) || /fun\s+onNewIntent\s*\(/.test(activity)) {
      throw new Error("Unexpected MainActivity.kt. Integrate the incoming share hook before building.");
    }
    let next = activity.replace(declaration, `$&
  private val cloudNotesShare = app.cloudnotes.mobile.capture.IncomingShare(this)
  override fun onNewIntent(intent: android.content.Intent) {
    super.onNewIntent(intent)
    cloudNotesShare.offer(intent)
  }
`);
    if (!/fun\s+onWebViewCreate\s*\(/.test(next)) {
      next = next.replace(declaration, `$&
  override fun onWebViewCreate(webView: android.webkit.WebView) {
    super.onWebViewCreate(webView)
  }
`);
    }
    if (!next.includes("super.onWebViewCreate(webView)")) throw new Error("Missing WebView hook");
    writeFileSync(path, next.replace("super.onWebViewCreate(webView)", "$&\n    cloudNotesShare.bind(webView)"));
  }
  if (!xml.includes('android:name="android.app.shortcuts"')) {
    const launcher = /<activity\b[^>]*android:name="(?:app\.cloudnotes\.desktop)?\.MainActivity"[^>]*>/;
    if (!launcher.test(xml)) throw new Error("Missing launcher activity for capture shortcut");
    xml = xml.replace(launcher, `$&
            <meta-data android:name="android.app.shortcuts" android:resource="@xml/capture_shortcuts"/>
            <intent-filter>
                <action android:name="android.intent.action.SEND"/>
                <category android:name="android.intent.category.DEFAULT"/>
                <data android:mimeType="*/*"/>
            </intent-filter>`).replace("</application>", `
        <receiver android:name="app.cloudnotes.mobile.capture.CaptureWidget" android:exported="false"
                  android:label="@string/capture_note">
            <intent-filter><action android:name="android.appwidget.action.APPWIDGET_UPDATE"/></intent-filter>
            <meta-data android:name="android.appwidget.provider" android:resource="@xml/capture_widget"/>
        </receiver>
    </application>`);
  }
  const capture = join(main, "java/app/cloudnotes/mobile/capture");
  mkdirSync(capture, { recursive: true });
  cpSync(join(dirname(script), "android/IncomingShare.kt"), join(capture, "IncomingShare.kt"));
  const resource = (file, contents) => {
    const path = join(main, "res", file);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, contents);
  };
  const appId = "app.cloudnotes.desktop" + (process.env.CLOUDNOTES_TEST_APK === "1" ? ".testing" : "");
  resource("values/capture.xml", '<resources><string name="capture_note">快速记录</string></resources>');
  resource("xml/capture_shortcuts.xml", `<shortcuts xmlns:android="http://schemas.android.com/apk/res/android">
  <shortcut android:shortcutId="quick_capture" android:shortcutShortLabel="@string/capture_note">
    <intent android:action="app.cloudnotes.QUICK_CAPTURE"
        android:targetPackage="${appId}" android:targetClass="app.cloudnotes.desktop.MainActivity"/>
  </shortcut>
</shortcuts>`);
  resource("xml/capture_widget.xml", `<appwidget-provider xmlns:android="http://schemas.android.com/apk/res/android"
    android:initialLayout="@layout/capture_widget" android:minWidth="100dp" android:minHeight="44dp"
    android:updatePeriodMillis="0" android:widgetCategory="home_screen"/>`);
  resource("layout/capture_widget.xml", `<TextView xmlns:android="http://schemas.android.com/apk/res/android"
    android:id="@+id/capture_note" android:layout_width="match_parent" android:layout_height="match_parent"
    android:gravity="center" android:text="@string/capture_note" android:textSize="16sp"
    android:textColor="#ffffff" android:background="#3156be"/>`);
  return xml;
}

function installBiometric(root, main, xml) {
  if (!/<uses-permission\b[^>]*android:name="android.permission.USE_BIOMETRIC"/.test(xml)) {
    xml = xml.replace(/<application\b/, '<uses-permission android:name="android.permission.USE_BIOMETRIC"/>\n    <application');
  }
  const gradle = join(root, "app/build.gradle.kts");
  if (existsSync(gradle)) {
    const source = readFileSync(gradle, "utf8");
    if (!source.includes("androidx.biometric:biometric")) {
      writeFileSync(gradle, source + `\ndependencies {\n    implementation("androidx.biometric:biometric:1.1.0")\n}\n`);
    }
  }
  if (/<activity\b/.test(xml)) {
    const path = mainActivity(main);
    const activity = readFileSync(path, "utf8");
    const hook = "super.onWebViewCreate(webView)";
    const bind = "app.cloudnotes.mobile.security.CloudNotesBiometric.bind(this)";
    if (activity.includes(hook) && !activity.includes(bind)) {
      writeFileSync(path, activity.replace(hook, hook + "\n    " + bind));
    }
  }
  return xml;
}

export function prepareAndroid(root, icons) {
  const main = join(root, "app/src/main");
  const manifest = join(main, "AndroidManifest.xml");
  let xml = readFileSync(manifest, "utf8");
  if (!/<manifest\b/.test(xml) || !/<application\b/.test(xml)) throw new Error("Invalid AndroidManifest.xml");
  if (!/<uses-permission\b[^>]*android:name="android.permission.INTERNET"/.test(xml)) {
    xml = xml.replace(/<application\b/, '<uses-permission android:name="android.permission.INTERNET"/>\n    <application');
  }
  xml = /android:allowBackup=/.test(xml)
    ? xml.replace(/android:allowBackup="[^"]*"/, 'android:allowBackup="false"')
    : xml.replace(/<application\b/, '<application android:allowBackup="false"');
  xml = installLocalNetwork(root, main, xml);
  xml = installCapture(root, main, xml);
  xml = installBiometric(root, main, xml);
  writeFileSync(manifest, installSafeArea(main, xml));
  const security = join(main, "java/app/cloudnotes/mobile/security");
  mkdirSync(security, { recursive: true });
  cpSync(join(dirname(script), "android/CloudNotesCredentials.java"), join(security, "CloudNotesCredentials.java"));
  cpSync(join(dirname(script), "android/CloudNotesBiometric.kt"), join(security, "CloudNotesBiometric.kt"));
  cpSync(join(icons, "android"), join(main, "res"), { recursive: true });
}

export function prepareIos(root, icons) {
  const sets = readdirSync(root, { recursive: true }).filter((name) => name.endsWith("AppIcon.appiconset"));
  if (sets.length !== 1) throw new Error("Expected one generated AppIcon.appiconset in " + root);
  cpSync(join(icons, "ios"), join(root, sets[0]), { recursive: true });
}

if (resolve(process.argv[1]) === script) {
  const [, , platform, action = "init", ...args] = process.argv;
  if (!["android", "ios"].includes(platform) || !["init", "build"].includes(action)) {
    throw new Error("Usage: node native.mjs <android|ios> [init|build] [Tauri build flags]");
  }
  const project = join(tauriRoot, "gen", platform === "ios" ? "apple" : "android");
  if (!existsSync(project)) run(platform, "init", "--ci", "--skip-targets-install");
  const icons = mkdtempSync(join(tmpdir(), "cloudnotes-icons-"));
  try {
    run("icon", join(tauriRoot, "icons/icon.png"), "--output", icons, "--ios-color", "#0b1230");
    (platform === "ios" ? prepareIos : prepareAndroid)(project, icons);
    if (platform === "ios") {
      const config = JSON.parse(readFileSync(join(tauriRoot, "tauri.conf.json"), "utf8"));
      installIosCapture(project, config, args);
    }
  } finally {
    rmSync(icons, { recursive: true, force: true });
  }
  if (action === "build") run(platform, "build", "--ci", ...args);
}
