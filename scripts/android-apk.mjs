// Ship self-contained APKs with separate application IDs and signing identities.
import { spawnSync } from "node:child_process";
import { createHash, randomBytes, X509Certificate } from "node:crypto";
import {
  copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync,
  readdirSync, renameSync, rmSync, statSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const script = fileURLToPath(import.meta.url);
const releaseId = "app.cloudnotes.desktop";
const sourceRoot = resolve(dirname(script), "..");
const abis = new Map([
  ["aarch64", "arm64-v8a"], ["armv7", "armeabi-v7a"], ["i686", "x86"], ["x86_64", "x86_64"],
]);
const usage = "node scripts/android-apk.mjs [--mode debug|release] [--version-code N] [--targets aarch64,armv7,i686,x86_64] [--out-dir target/mobile/android]";

function versionCode(raw, allowZero = false) {
  if (!/^(0|[1-9]\d*)$/.test(raw) || Number(raw) > 2100000000 || (!allowZero && Number(raw) === 0)) {
    throw new Error("Invalid Android versionCode.");
  }
  return Number(raw);
}

export function releaseVersion(version, override, previous) {
  const parts = /^(\d+)\.(\d+)\.(\d+)$/.exec(version);
  if (!parts || Number(parts[2]) >= 1000 || Number(parts[3]) >= 1000) {
    throw new Error("Use a stable major.minor.patch version with minor and patch below 1000.");
  }
  const code = versionCode(override ?? Number(parts[1]) * 1000000 + Number(parts[2]) * 1000 + Number(parts[3]));
  if (previous != null && code <= versionCode(previous, true)) {
    throw new Error("Android versionCode must increase over the previous release.");
  }
  return code;
}

function appVersion(root, override, previous) {
  const config = JSON.parse(readFileSync(join(root, "apps/cloudnotes/src-tauri/tauri.conf.json"), "utf8"));
  if (config.identifier !== releaseId) throw new Error("Android application ID differs from the installed app.");
  const base = releaseVersion(config.version, config.bundle?.android?.versionCode);
  const automatic = previous == null ? base : Math.max(base, versionCode(previous, true) + 1);
  const code = releaseVersion(config.version, override ?? automatic, previous);
  if (code < base) throw new Error("Android versionCode must not be below the configured release.");
  return { config, versionCode: code };
}

// No signing secrets reach this step. The previous public version code can be used to select the next one.
export function releasePreflight(env, root = sourceRoot) {
  const required = [
    "ANDROID_KEYSTORE_BASE64", "ANDROID_KEY_ALIAS", "ANDROID_KEYSTORE_PASSWORD",
    "ANDROID_SIGNER_SHA256", "ANDROID_PREVIOUS_VERSION_CODE",
  ];
  const missing = required.filter((name) => env["HAS_" + name]?.toLowerCase() !== "true");
  if (missing.length) throw new Error("Missing android-release settings: " + missing.join(", ") + ".");
  // GitHub supplies an empty string for an omitted workflow_dispatch input.
  return appVersion(root, env.NEXT_CODE || undefined, env.ANDROID_PREVIOUS_VERSION_CODE).versionCode;
}

export function options(args) {
  const { values } = parseArgs({ args, options: {
    mode: { type: "string", default: "release" },
    "version-code": { type: "string" },
    targets: { type: "string", default: "aarch64" },
    "out-dir": { type: "string", default: "target/mobile/android" },
  } });
  const targets = values.targets.split(",").map((target) => target.trim());
  if (!["debug", "release"].includes(values.mode) || !values["out-dir"].trim()
      || targets.some((target) => !abis.has(target)) || new Set(targets).size !== targets.length) {
    throw new Error(usage);
  }
  return { mode: values.mode, targets, versionCode: values["version-code"], out: resolve(values["out-dir"]) };
}

function signingKey(mode, env) {
  if (mode === "debug") {
    const password = randomBytes(24).toString("hex");
    return { alias: "androiddebugkey", password, keyPassword: password };
  }
  const { ANDROID_KEYSTORE_PATH: path, ANDROID_KEYSTORE_BASE64: data,
    ANDROID_KEY_ALIAS: alias, ANDROID_KEYSTORE_PASSWORD: password, ANDROID_KEY_PASSWORD } = env;
  if (Boolean(path) === Boolean(data) || !alias?.trim() || !password) {
    throw new Error("Release requires ANDROID_KEY_ALIAS, ANDROID_KEYSTORE_PASSWORD and exactly one of ANDROID_KEYSTORE_PATH or ANDROID_KEYSTORE_BASE64.");
  }
  const key = { alias, password, keyPassword: ANDROID_KEY_PASSWORD || password };
  if (path) {
    if (!existsSync(path) || !statSync(path).isFile()) throw new Error("Cannot read ANDROID_KEYSTORE_PATH.");
    key.path = resolve(path);
  } else {
    const encoded = data.replace(/\s+/g, "");
    key.bytes = Buffer.from(encoded, "base64");
    if (!key.bytes.length || key.bytes.toString("base64") !== encoded) throw new Error("Invalid ANDROID_KEYSTORE_BASE64.");
  }
  return key;
}

function toolchain(env) {
  const sdk = env.ANDROID_HOME || env.ANDROID_SDK_ROOT;
  if (!sdk || !existsSync(join(sdk, "build-tools")) || !env.JAVA_HOME || !env.NDK_HOME) {
    throw new Error("Set JAVA_HOME, ANDROID_HOME and NDK_HOME and install Android SDK Build Tools 35 or newer.");
  }
  const ext = process.platform === "win32" ? ".exe" : "";
  const bin = (base, name) => join(base, name + ext);
  const javaBin = join(env.JAVA_HOME, "bin");
  const root = join(sdk, "build-tools");
  const versions = readdirSync(root).filter((v) => /^\d+\.\d+\.\d+$/.test(v) && parseInt(v, 10) >= 35)
    .sort((a, b) => b.localeCompare(a, "en", { numeric: true }));
  for (const version of versions) {
    const path = join(root, version);
    const tools = { java: bin(javaBin, "java"), keytool: bin(javaBin, "keytool"),
      jar: bin(javaBin, "jar"), aapt: bin(path, "aapt"), align: bin(path, "zipalign"),
      signer: join(path, "lib/apksigner.jar") };
    if (Object.values(tools).every(existsSync) && existsSync(join(env.NDK_HOME, "toolchains/llvm"))) return tools;
  }
  throw new Error("Missing JDK, NDK or Android SDK Build Tools 35+ including apksigner, zipalign and aapt.");
}

function run(executable, args, env, showLog = false) {
  const result = spawnSync(executable, args, {
    stdio: showLog ? "inherit" : ["ignore", "pipe", "pipe"], env, encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  // Signing tools may include keystore locations or aliases in diagnostics.
  if (result.status !== 0) throw new Error("Android " + (showLog ? "build" : basename(executable) + " " + (args[0] === "-jar" ? args[2] : args[0])) + " failed. Check the toolchain and signing configuration.");
  return result.stdout;
}

export function checkApk({ metadata, files, certificates, expectedCertificate }, { mode, targets, versionCode, version, fingerprint }, identifier) {
  if (mode === "release" && identifier !== releaseId) throw new Error("Unexpected release application ID.");
  if (!metadata.includes("package: name='" + identifier + "'") || !metadata.includes("android.permission.INTERNET")
      || metadata.includes("application-debuggable")) throw new Error("Unexpected Android package ID, network permission or debug mode.");
  if ((versionCode != null && !metadata.includes("versionCode='" + versionCode + "'"))
      || (version != null && !metadata.includes("versionName='" + version + "'"))) {
    throw new Error("Packaged Android version does not match the requested version.");
  }
  const libraries = [...files.matchAll(/^lib\/([^/]+)\/libcloudnotes_tauri_lib\.so\r?$/gm)].map((match) => match[1]);
  if (libraries.length !== targets.length || !targets.every((target) => libraries.includes(abis.get(target)))) {
    throw new Error("APK does not contain the selected native architectures.");
  }
  // Use the actual certificate, independent of apksigner's human-readable labels.
  const pems = certificates.match(/-----BEGIN CERTIFICATE-----[\s\S]+?-----END CERTIFICATE-----/g) || [];
  if (pems.length !== 1) throw new Error("Expected exactly one verified APK signing certificate.");
  const signer = new X509Certificate(pems[0]);
  if (fingerprint != null && signer.fingerprint256.replaceAll(":", "") !== fingerprint.replaceAll(":", "").toUpperCase()) {
    throw new Error("Release certificate differs from the installed app's pinned signing identity.");
  }
  if (!signer.raw.equals(new X509Certificate(expectedCertificate).raw)) {
    throw new Error("APK signer does not match the selected keystore entry.");
  }
  const debug = /^CN=Android Debug$/im.test(signer.subject);
  if (debug !== (mode === "debug")) {
    throw new Error("APK signer does not match the requested signing mode.");
  }
}

export function build(options, env = process.env, root = sourceRoot, exec = run) {
  const { mode, targets, out } = options;
  const key = signingKey(mode, env);
  if (mode === "release" && (!env.ANDROID_SIGNER_SHA256 || !env.ANDROID_PREVIOUS_VERSION_CODE)) {
    throw new Error("Release requires ANDROID_SIGNER_SHA256 and ANDROID_PREVIOUS_VERSION_CODE for upgrade checks.");
  }
  const tools = toolchain(env);
  const tauri = join(root, "apps/cloudnotes/src-tauri");
  const { config, versionCode } = appVersion(root, options.versionCode,
    mode === "release" ? env.ANDROID_PREVIOUS_VERSION_CODE : undefined);
  const fingerprint = mode === "release" ? env.ANDROID_SIGNER_SHA256 : undefined;
  if (fingerprint != null && !/^[a-f0-9]{64}$/i.test(fingerprint.replaceAll(":", ""))) {
    throw new Error("Invalid ANDROID_SIGNER_SHA256.");
  }
  const clean = Object.fromEntries(Object.entries(env).filter(([name]) =>
    !/^(ANDROID_KEY|TAURI_SIGNING_|GITHUB_TOKEN$|GH_TOKEN$)/i.test(name)));
  clean.ANDROID_HOME ||= env.ANDROID_SDK_ROOT;
  clean.CLOUDNOTES_TEST_APK = mode === "debug" ? "1" : "0";
  // Tauri's universal flavor packages just the requested --target list. Keep
  // existing artifacts out of the candidate set, even on incremental builds.
  const release = join(tauri, "gen/android/app/build/outputs/apk/universal/release");
  const candidates = () => existsSync(release)
    ? readdirSync(release).filter((name) => name.endsWith("-unsigned.apk")).map((name) => join(release, name))
    : [];
  const before = new Map(candidates().map((path) => [path, lstatSync(path, { bigint: true }).ctimeNs]));
  const fresh = () => candidates().filter((path) => {
    const stat = lstatSync(path, { bigint: true });
    return stat.isFile() && stat.ctimeNs !== before.get(path);
  });
  const work = mkdtempSync(join(tmpdir(), "cloudnotes-apk-"));
  try {
    const flags = ["--config", JSON.stringify({ build: { devUrl: null }, bundle: { android: { versionCode } } }), "--apk", "--target", ...targets];
    exec(process.execPath, [join(tauri, "mobile-bridges/native.mjs"), "android", "build", ...flags], clean, true);
    const unsigned = fresh();
    if (unsigned.length !== 1) throw new Error("Expected one newly built unsigned universal APK. Clean the generated Android Gradle build and retry.");
    const aligned = join(work, "aligned.apk");
    const signed = join(work, "signed.apk");
    exec(tools.align, ["-P", "16", "4", unsigned[0], aligned], clean);
    const store = key.path || join(work, "signing.keystore");
    const signingEnv = { ...clean, CN_STORE_PASS: key.password, CN_KEY_PASS: key.keyPassword };
    if (mode === "debug") {
      exec(tools.keytool, ["-genkeypair", "-noprompt", "-alias", key.alias, "-keystore", store,
        "-storepass:env", "CN_STORE_PASS", "-keypass:env", "CN_KEY_PASS", "-keyalg", "RSA",
        "-keysize", "2048", "-validity", "10950", "-dname", "CN=Android Debug,O=Android,C=US"], signingEnv);
    } else if (key.bytes) {
      writeFileSync(store, key.bytes, { flag: "wx", mode: 0o600 });
    }
    exec(tools.java, ["-jar", tools.signer, "sign", "--ks", store, "--ks-key-alias", key.alias,
      "--ks-pass", "env:CN_STORE_PASS", "--key-pass", "env:CN_KEY_PASS", "--out", signed, aligned], signingEnv);
    const expectedCertificate = exec(tools.keytool, ["-exportcert", "-rfc", "-alias", key.alias,
      "-keystore", store, "-storepass:env", "CN_STORE_PASS"], signingEnv);
    const certificates = exec(tools.java, ["-jar", tools.signer, "verify", "--print-certs-pem", signed], clean);
    exec(tools.align, ["-c", "-P", "16", "4", signed], clean);
    const metadata = exec(tools.aapt, ["dump", "badging", signed], clean);
    const files = exec(tools.jar, ["tf", signed], clean);
    const identifier = config.identifier + (mode === "debug" ? ".testing" : "");
    checkApk({ metadata, files, certificates, expectedCertificate },
      { ...options, versionCode, version: config.version, fingerprint }, identifier);

    const name = "CloudNotes-" + config.version + "-" + versionCode + "-android-" + targets.join("-") + "-" + mode + ".apk";
    const digest = createHash("sha256").update(readFileSync(signed)).digest("hex");
    mkdirSync(out, { recursive: true });
    const staging = mkdtempSync(join(out, ".verified-"));
    try {
      copyFileSync(signed, join(staging, name));
      writeFileSync(join(staging, name + ".sha256"), digest + "  " + name + "\n");
      for (const file of [name, name + ".sha256"]) renameSync(join(staging, file), join(out, file));
    } finally {
      rmSync(staging, { recursive: true, force: true });
    }
    return join(out, name);
  } finally {
    key.bytes?.fill(0);
    rmSync(work, { recursive: true, force: true });
    for (const path of fresh()) rmSync(path, { force: true });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === script) {
  try {
    if (process.argv.includes("--help")) console.log(usage);
    else if (process.argv.length === 3 && process.argv[2] === "--check-release") console.log(releasePreflight(process.env));
    else console.log("Verified APK", build(options(process.argv.slice(2))));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
