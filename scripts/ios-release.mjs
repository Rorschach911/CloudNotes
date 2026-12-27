// Run on a provisioned macOS host. Builds locally; never uploads to Apple.
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export function iosBuildArgs(method, number, team) {
  if (!["debugging", "release-testing", "app-store-connect"].includes(method)
      || !/^[1-9]\d{0,3}$/.test(number) || !/^[A-Z0-9]{10}$/.test(team)) {
    throw new Error("Set APPLE_DEVELOPMENT_TEAM and use ios-release.mjs <debugging|release-testing|app-store-connect> <1-9999>");
  }
  const config = { bundle: { iOS: { developmentTeam: team, bundleVersion: number } } };
  return ["ios", "build", "--target", "aarch64", "--export-method", method, "--config", JSON.stringify(config)];
}

export function verifyIosBundle(info, entitlements, config, number, team, suffix = "") {
  const group = "group." + config.identifier;
  const expected = config.identifier + suffix;
  const groups = entitlements["com.apple.security.application-groups"];
  if (info.CFBundleIdentifier !== expected || info.CFBundleVersion !== number
      || info.CFBundleShortVersionString !== config.version || info.CNShareGroup !== group
      || entitlements["com.apple.developer.team-identifier"] !== team
      || !Array.isArray(groups) || !groups.includes(group)) {
    throw new Error("Unexpected iOS identity, version, team or App Group for " + expected);
  }
  const point = suffix === ".share" ? "com.apple.share-services" : "com.apple.widgetkit-extension";
  if (suffix && info.NSExtension?.NSExtensionPointIdentifier !== point) {
    throw new Error("Unexpected iOS extension type for " + expected);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [, , method, number] = process.argv;
  const args = iosBuildArgs(method, number, process.env.APPLE_DEVELOPMENT_TEAM);
  if (process.platform !== "darwin") throw new Error("iOS packaging requires macOS and Xcode.");
  const root = resolve("apps/cloudnotes/src-tauri");
  const config = JSON.parse(readFileSync(join(root, "tauri.conf.json"), "utf8"));
  const build = join(root, "gen/apple/build");
  const candidates = () => existsSync(build) ? readdirSync(build, { recursive: true })
    .filter((file) => file.endsWith(".ipa")).map((name) => join(build, name)) : [];
  const before = new Map(candidates().map((path) => [path, statSync(path).ctimeMs]));
  execFileSync(process.execPath, [join(root, "mobile-bridges/native.mjs"), ...args], { stdio: "inherit" });
  const results = candidates().filter((path) => statSync(path).ctimeMs !== before.get(path));
  if (results.length !== 1) throw new Error("Expected one fresh signed IPA");
  const work = mkdtempSync(join(tmpdir(), "cloudnotes-ios-"));
  try {
    execFileSync("ditto", ["-x", "-k", results[0], work]);
    const payload = join(work, "Payload");
    const apps = readdirSync(payload).filter((name) => name.endsWith(".app"));
    if (apps.length !== 1) throw new Error("Expected one iOS application");
    const app = join(payload, apps[0]);
    for (const [name, suffix] of [["", ""], ["CloudNotesShare", ".share"], ["CloudNotesWidget", ".widget"]]) {
      const path = name ? join(app, "PlugIns", name + ".appex") : app;
      execFileSync("codesign", ["--verify", "--deep", "--strict", path]);
      const signed = execFileSync("codesign", ["-d", "--entitlements", ":-", path]);
      const plist = (input) => JSON.parse(execFileSync("plutil",
        ["-convert", "json", "-o", "-", "-"], { input, encoding: "utf8" }));
      verifyIosBundle(plist(readFileSync(join(path, "Info.plist"))), plist(signed),
        config, number, process.env.APPLE_DEVELOPMENT_TEAM, suffix);
    }
    const out = resolve("target/mobile/ios");
    mkdirSync(out, { recursive: true });
    const name = "CloudNotes-" + config.version + "-" + number + "-" + method + ".ipa";
    copyFileSync(results[0], join(out, name));
    console.log("Verified IPA", join(out, name));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}
