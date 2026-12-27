// Create a signed-update configuration and per-platform static feeds. No publication.
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

function baseUrl(value) {
  const url = URL.canParse(value) ? new URL(value) : null;
  if (!url || url.protocol !== "https:" || url.username || url.password || url.href.includes("#")
      || url.href.includes("?") || !url.pathname.endsWith("/")) {
    throw new Error("Set CLOUDNOTES_UPDATE_BASE_URL to an HTTPS update directory ending in /");
  }
  return url;
}

// CI passes presence flags only. Actual secrets are scoped to the signing steps.
export function releasePreflight(platform, env) {
  const required = ["CLOUDNOTES_UPDATE_BASE_URL", "CLOUDNOTES_UPDATER_PUBLIC_KEY", "HAS_TAURI_SIGNING_PRIVATE_KEY"];
  if (platform === "win32") {
    required.push("WINDOWS_CERTIFICATE_THUMBPRINT", "HAS_WINDOWS_CERTIFICATE_BASE64", "HAS_WINDOWS_CERTIFICATE_PASSWORD");
  } else if (platform === "darwin") {
    required.push("APPLE_SIGNING_IDENTITY", "APPLE_TEAM_ID", "HAS_APPLE_CERTIFICATE",
      "HAS_APPLE_CERTIFICATE_PASSWORD", "HAS_APPLE_ID", "HAS_APPLE_PASSWORD");
  } else throw new Error("Unsupported desktop release platform");
  const missing = required.filter((key) => key.startsWith("HAS_") ? env[key]?.toLowerCase() !== "true" : !env[key]?.trim())
    .map((key) => key.replace(/^HAS_/, ""));
  if (missing.length) throw new Error("Missing desktop-release settings: " + missing.join(", ") + ".");
  return releaseConfig(platform, env);
}

export function releaseConfig(platform, env) {
  const endpoints = [baseUrl(env.CLOUDNOTES_UPDATE_BASE_URL).href + "{{target}}-{{arch}}.json"];
  const pubkey = env.CLOUDNOTES_UPDATER_PUBLIC_KEY?.trim() ?? "";
  const decoded = Buffer.from(pubkey, "base64");
  const [comment, key] = decoded.toString().split(/\r?\n/);
  // Tauri wraps a two-line minisign public key. The second line encodes 42 bytes.
  if (decoded.toString("base64") !== pubkey || !comment.startsWith("untrusted comment:")
      || !/^[A-Za-z0-9+/]{56}$/.test(key)) {
    throw new Error("Set CLOUDNOTES_UPDATER_PUBLIC_KEY to the encoded Tauri public key.");
  }
  const bundle = { createUpdaterArtifacts: true };
  if (platform === "win32") {
    if (!/^[a-f0-9]{40}$/i.test(env.WINDOWS_CERTIFICATE_THUMBPRINT)) throw new Error("Missing Authenticode thumbprint");
    bundle.windows = {
      certificateThumbprint: env.WINDOWS_CERTIFICATE_THUMBPRINT,
      digestAlgorithm: "sha256", timestampUrl: "http://timestamp.digicert.com",
    };
  } else if (platform === "darwin") {
    if (!env.APPLE_SIGNING_IDENTITY?.startsWith("Developer ID Application:")) {
      throw new Error("Missing Apple Developer ID Application signing identity");
    }
    bundle.macOS = { signingIdentity: env.APPLE_SIGNING_IDENTITY };
  } else throw new Error("Unsupported desktop release platform");
  return { build: { beforeBuildCommand: null }, bundle, plugins: { updater: { endpoints, pubkey, requireSignedVersion: true } } };
}

export function stageDesktop(platform, dir, output, version, base) {
  const mac = platform === "darwin";
  if (!["win32", "darwin"].includes(platform) || !/^\d+\.\d+\.\d+$/.test(version)) {
    throw new Error("Expected a supported platform and a stable version");
  }
  function single(folder, suffix) {
    const files = readdirSync(join(dir, folder)).filter((name) => name.endsWith(suffix));
    if (files.length !== 1) throw new Error("Expected one " + suffix + " in " + folder);
    return join(dir, folder, files[0]);
  }
  const installer = mac ? single("macos", ".app.tar.gz") : single("nsis", "-setup.exe");
  const signature = readFileSync(installer + ".sig", "utf8").trim();
  const trusted = Buffer.from(signature, "base64").toString().split(/\r?\n/)
    .find((line) => line.startsWith("trusted comment:"));
  if (!trusted?.split("\t").includes("version:" + version)) {
    throw new Error("No matching signed version in the updater signature");
  }
  // Only manifests follow GitHub's latest release. Pin each installer to its signed tag.
  const feed = baseUrl(base);
  const github = feed.origin === "https://github.com"
    && /^\/[A-Za-z0-9-]+\/[A-Za-z0-9._-]+\/releases\/latest\/download\/$/.test(feed.pathname);
  const asset = "v" + version + "/" + encodeURIComponent(basename(installer));
  const url = new URL(github ? "../../download/" + asset : asset, feed).href;
  const targetDir = join(output, "v" + version);
  if (existsSync(output)) throw new Error("Use an empty staging location for this build");
  mkdirSync(targetDir, { recursive: true });
  const assets = [installer, installer + ".sig"];
  if (mac) assets.push(single("dmg", ".dmg"));
  for (const path of assets) copyFileSync(path, join(targetDir, basename(path)));
  for (const platformKey of mac ? ["darwin-aarch64", "darwin-x86_64"] : ["windows-x86_64"]) {
    const manifest = { version, platforms: { [platformKey]: { signature, url } } };
    writeFileSync(join(output, platformKey + ".json"), JSON.stringify(manifest, null, 2) + "\n");
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = resolve("target");
  const config = JSON.parse(readFileSync("apps/cloudnotes/src-tauri/tauri.conf.json", "utf8"));
  if (process.argv[2] === "config") {
    const configForRunner = process.argv.includes("--ci") ? releasePreflight : releaseConfig;
    const settings = configForRunner(process.platform, process.env);
    mkdirSync(root, { recursive: true });
    writeFileSync(join(root, "desktop.conf.json"), JSON.stringify(settings));
  } else if (process.argv[2] === "stage") {
    stageDesktop(process.platform, resolve(process.argv[3]), join(root, "desktop-release"),
      config.version, process.env.CLOUDNOTES_UPDATE_BASE_URL);
  } else throw new Error("Use config or stage <bundle-directory>");
}
