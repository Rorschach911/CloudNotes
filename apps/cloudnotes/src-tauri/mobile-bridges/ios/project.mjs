import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const source = dirname(fileURLToPath(import.meta.url));

// Keep the generated Tauri spec untouched. XcodeGen merges dictionaries and
// appends arrays, so Rust build phases, app resources and entitlements survive.
export function captureSpec(project, config, team, number) {
  const target = project.match(/^  ([\w.-]+_iOS):\s*$/m)?.[1];
  const identifier = config.identifier;
  if (!target || !project.includes("entitlements:") || !project.includes("dependencies:") ||
      !/^[\w.-]+$/.test(identifier) || (team && !/^[A-Z0-9]{10}$/.test(team))) {
    throw new Error("Expected a Tauri iOS project with app entitlements and a valid signing team.");
  }
  const group = "group." + identifier;
  const permissions = { "com.apple.security.application-groups": [group] };
  const shared = "CloudNotesCapture/ShareInbox.swift";
  const intent = "CloudNotesCapture/QuickCaptureIntent.swift";
  const hostSettings = { SWIFT_VERSION: "5.0", ...(team ? { DEVELOPMENT_TEAM: team } : {}) };
  const appVersion = config.version;
  const buildNumber = number || project.match(/^\s+CFBundleVersion:\s*["']?([\d.]+)/m)?.[1] || appVersion;
  const ext = (name, suffix, min, files, extension) => ({
    type: "app-extension", platform: "iOS", deploymentTarget: min,
    sources: files,
    settings: { base: {
      ...hostSettings, APPLICATION_EXTENSION_API_ONLY: "YES", SKIP_INSTALL: "YES",
      PRODUCT_BUNDLE_IDENTIFIER: identifier + "." + suffix,
      PRODUCT_NAME: name, CODE_SIGN_STYLE: "Automatic",
      MARKETING_VERSION: appVersion, CURRENT_PROJECT_VERSION: buildNumber,
    } },
    entitlements: { path: "CloudNotesCapture/" + name + ".entitlements", properties: permissions },
    info: { path: "CloudNotesCapture/" + name + "-Info.plist", properties: {
      CNShareGroup: group, CFBundleDisplayName: "CloudNotes",
      CFBundleShortVersionString: appVersion, CFBundleVersion: buildNumber,
      NSExtension: extension,
    } },
  });
  return {
    include: "project.yml",
    targets: {
      [target]: {
        sources: [shared, intent],
        settings: { base: hostSettings },
        info: { properties: {
          CNShareGroup: group,
          CFBundleShortVersionString: appVersion,
          CFBundleVersion: buildNumber,
          NSFaceIDUsageDescription: "使用面容 ID 或触控 ID 快速登录并解锁你的 CloudNotes 加密笔记库",
        } },
        entitlements: { properties: permissions },
        dependencies: ["CloudNotesShare", "CloudNotesWidget"].map((target) => ({ target, embed: true })),
      },
      CloudNotesShare: ext("CloudNotesShare", "share", "14.0",
        [shared, "CloudNotesCapture/ShareViewController.swift"], {
          NSExtensionPointIdentifier: "com.apple.share-services",
          NSExtensionPrincipalClass: "$(PRODUCT_MODULE_NAME).ShareViewController",
          NSExtensionAttributes: { NSExtensionActivationRule: {
            NSExtensionActivationSupportsText: true,
            NSExtensionActivationSupportsWebURLWithMaxCount: 1,
            NSExtensionActivationSupportsImageWithMaxCount: 1,
            NSExtensionActivationSupportsFileWithMaxCount: 1,
          } },
        }),
      CloudNotesWidget: ext("CloudNotesWidget", "widget", "17.0",
        [shared, intent, "CloudNotesCapture/CaptureWidget.swift"],
        { NSExtensionPointIdentifier: "com.apple.widgetkit-extension" }),
    },
  };
}

export function installIosCapture(root, config, args, exec = execFileSync) {
  const original = readFileSync(join(root, "project.yml"), "utf8");
  const index = args.indexOf("--config");
  let override;
  if (index !== -1) {
    const input = args[index + 1];
    override = JSON.parse(input.startsWith("{") ? input : readFileSync(input, "utf8"));
  }
  const ios = override?.bundle?.iOS || config.bundle?.iOS;
  const spec = captureSpec(original, { ...config, ...override }, ios?.developmentTeam || process.env.APPLE_DEVELOPMENT_TEAM, ios?.bundleVersion);
  const dir = join(root, "CloudNotesCapture");
  mkdirSync(dir, { recursive: true });
  for (const name of ["ShareInbox", "ShareViewController", "QuickCaptureIntent", "CaptureWidget"]) {
    cpSync(join(source, name + ".swift"), join(dir, name + ".swift"));
  }
  writeFileSync(join(root, "CloudNotesCapture.json"), JSON.stringify(spec, null, 2) + "\n");
  const options = { cwd: root, stdio: "inherit" };
  exec("xcodegen", ["generate", "--spec", "CloudNotesCapture.json"], options);
  const podfile = join(root, "Podfile");
  if (existsSync(podfile) && /^\s*pod\s+/m.test(readFileSync(podfile, "utf8"))) {
    exec("pod", ["install"], options);
  }
}
