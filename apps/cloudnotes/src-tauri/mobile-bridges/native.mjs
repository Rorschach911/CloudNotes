// Run from any directory with Node 22. All platform workspaces remain local.
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(import.meta.url);
const tauriRoot = resolve(dirname(script), "..");
const run = (...args) => {
  const cli = createRequire(import.meta.url).resolve("@tauri-apps/cli/tauri.js");
  const result = spawnSync(process.execPath, [cli, ...args], { cwd: dirname(tauriRoot), stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error("Tauri " + args[0] + " failed");
};

function installLocalNetwork(root, main, xml) {
  const gradle = join(root, "app/build.gradle.kts");
  if (!existsSync(gradle)) return xml;
  // Tauri 2.13.1 generates a literal targetSdk and includes AndroidX WebKit.
  // Android explicitly forbids requesting this permission for targetSdk < 37.
  const source = readFileSync(gradle, "utf8");
  const target = source.match(/^\s*targetSdk\s*=\s*(\d+)\b/m);
  if (!target || Number(target[1]) < 37) return xml;
  const activities = readdirSync(main, { recursive: true }).filter((name) => /(^|[\\/])MainActivity\.kt$/.test(name));
  if (activities.length !== 1) throw new Error("Expected one generated MainActivity.kt");
  const path = join(main, activities[0]);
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
  writeFileSync(manifest, installLocalNetwork(root, main, xml));
  const security = join(main, "java/app/cloudnotes/mobile/security");
  mkdirSync(security, { recursive: true });
  cpSync(join(dirname(script), "android/CloudNotesCredentials.java"), join(security, "CloudNotesCredentials.java"));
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
  } finally {
    rmSync(icons, { recursive: true, force: true });
  }
  if (action === "build") run(platform, "build", "--ci", ...args);
}
