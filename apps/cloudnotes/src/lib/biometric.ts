import { invoke } from "@tauri-apps/api/core";
import type { SecurityStatus } from "@cloudnotes/shared-types";
import { nativeShell, remoteAddress, remoteSessionId } from "./connection";
import { readWebSession, SESSION_ENDED, webGet, webPost, type WebSessionUser } from "./web";

export interface BiometricCapability {
  available: boolean;
  kind: "touch_id" | "face_id" | "fingerprint" | "biometric" | "none" | string;
  label: string;
  platform: string;
}

export interface RemoteBiometricInfo {
  address: string;
  device_id: string;
  user_id: string;
  username: string;
  device_name: string;
  platform: string;
}

export interface ServerBiometricDevice {
  id: string;
  name: string;
  platform: string;
  created_at: number;
  last_used_at?: number | null;
}

export interface BiometricPrefs {
  /** 进入登录页或锁屏页时是否默认自动弹出生物认证框 */
  autoPrompt: boolean;
  /** 服务器模式下是否允许使用生物认证解锁 PIN 码 */
  pinUnlock: boolean;
  /** 已暂不开启首次引导的用户 ID */
  dismissedEnrollUserId?: string;
}

interface NativeReply {
  status: number;
  body: string;
}

const PREF_PREFIX = "cloudnotes.biometric.v1:";
const NONE_CAP: BiometricCapability = { available: false, kind: "none", label: "", platform: "web" };

let cachedCap: Promise<BiometricCapability> | null = null;

function prefKey(scope: string | null) {
  return PREF_PREFIX + (scope ?? "local");
}

export function getBiometricPrefs(scope: string | null = remoteAddress()): BiometricPrefs {
  try {
    const raw = JSON.parse(window.localStorage.getItem(prefKey(scope)) ?? "null");
    if (raw && typeof raw === "object") {
      return {
        autoPrompt: raw.autoPrompt !== false,
        pinUnlock: raw.pinUnlock !== false,
        dismissedEnrollUserId: typeof raw.dismissedEnrollUserId === "string" ? raw.dismissedEnrollUserId : undefined,
      };
    }
  } catch { /* 存储不可用时回退默认配置 */ }
  return { autoPrompt: true, pinUnlock: true };
}

export function saveBiometricPrefs(patch: Partial<BiometricPrefs>, scope: string | null = remoteAddress()): BiometricPrefs {
  const next = { ...getBiometricPrefs(scope), ...patch };
  try {
    window.localStorage.setItem(prefKey(scope), JSON.stringify(next));
  } catch { /* 忽略隐私模式写入失败 */ }
  return next;
}

/** 统一返回面向用户的生物认证名称（优先具体硬件名称，否则“指纹 / 面容认证”）。 */
export function biometricLabel(cap?: BiometricCapability | null): string {
  if (cap?.label) return cap.label;
  return "指纹 / 面容认证";
}

/** 判断异常是否为用户主动取消生物认证弹窗。 */
export function isBiometricCanceled(err: unknown): boolean {
  const msg = err instanceof Error ? err.message : String(err ?? "");
  return msg.includes("BIOMETRIC_CANCELED");
}

/** 查询当前原生设备的硬件生物认证能力（结果进程内缓存）。 */
export function getBiometricCapability(forceRefresh = false): Promise<BiometricCapability> {
  if (!nativeShell()) return Promise.resolve(NONE_CAP);
  if (!cachedCap || forceRefresh) {
    cachedCap = invoke<BiometricCapability>("biometric_capability").catch(() => NONE_CAP);
  }
  return cachedCap;
}

/** 测试辅助：重置缓存的能力对象。 */
export function resetBiometricCapabilityCache() {
  cachedCap = null;
}

/** 查询指定服务器在本机钥匙串中是否已绑定生物认证（仅返回脱敏元信息）。 */
export async function getRemoteBiometric(address: string | null = remoteAddress()): Promise<RemoteBiometricInfo | null> {
  if (!nativeShell() || !address) return null;
  try {
    return await invoke<RemoteBiometricInfo | null>("biometric_remote_status", { address });
  } catch {
    return null;
  }
}

/** 在已登录并解锁的设备上绑定本机生物认证登录与解锁。 */
export async function enrollRemoteBiometric(
  user: WebSessionUser,
  deviceName?: string,
  address: string | null = remoteAddress(),
): Promise<RemoteBiometricInfo> {
  if (!nativeShell() || !address) throw new Error("仅原生手机端和桌面端支持硬件生物认证。");
  const info = await invoke<RemoteBiometricInfo>("biometric_remote_enroll", {
    address,
    session: user.session_id,
    userId: user.id,
    username: user.username,
    deviceName: deviceName ?? null,
  });
  saveBiometricPrefs({ pinUnlock: true, dismissedEnrollUserId: undefined }, address);
  return info;
}

function parseReplyError(reply: NativeReply, fallback: string): string {
  try {
    const parsed = JSON.parse(reply.body);
    if (typeof parsed?.detail === "string" && parsed.detail) return parsed.detail;
    if (typeof parsed?.message === "string" && parsed.message) return parsed.message;
  } catch { /* 非 JSON 响应走默认文案 */ }
  if (reply.status === 429) return "尝试次数过多，请稍后重试。";
  return fallback;
}

/** 使用本机生物认证一步完成服务器登录（无需密码/动态码/密钥）。 */
export async function loginWithBiometric(address: string | null = remoteAddress()): Promise<WebSessionUser> {
  if (!nativeShell() || !address) throw new Error("当前环境不支持生物认证登录。");
  const reply = await invoke<NativeReply>("biometric_remote_login", { address });
  if (reply.status !== 200) {
    throw new Error(parseReplyError(reply, "生物认证登录失败，请改用密码或其他方式登录。"));
  }
  const result = JSON.parse(reply.body) as WebSessionUser;
  const current = await readWebSession();
  if (!current || current.session_id !== result.session_id) {
    throw new Error("无法保存登录会话，请检查服务器配置后重试。");
  }
  try {
    const channel = new BroadcastChannel("cloudnotes-web");
    channel.postMessage(SESSION_ENDED);
    channel.close();
  } catch { /* 忽略 BroadcastChannel 不可用 */ }
  return current;
}

/** 在已登录但被 PIN 锁定的服务器会话中，通过生物认证直接解除 PIN 锁。 */
export async function unlockRemoteWithBiometric(
  address: string | null = remoteAddress(),
  session: string | null = remoteSessionId(),
): Promise<SecurityStatus> {
  if (!nativeShell() || !address || !session) throw new Error("当前会话不支持生物认证解锁。");
  const reply = await invoke<NativeReply>("biometric_remote_unlock", { address, session });
  if (reply.status !== 200) {
    throw new Error(parseReplyError(reply, "生物认证解锁失败，请输入 PIN 码解锁。"));
  }
  return JSON.parse(reply.body) as SecurityStatus;
}

/** 清除本机对指定服务器的生物认证绑定（可选同步在服务端吊销该设备）。 */
export async function forgetRemoteBiometric(
  address: string | null = remoteAddress(),
  revokeOnServer = true,
): Promise<void> {
  if (!nativeShell() || !address) return;
  await invoke("biometric_remote_forget", {
    address,
    session: remoteSessionId(),
    revokeOnServer,
  });
}

/** 本地模式：使用本机生物认证解锁本地保险库 PIN 锁。 */
export function unlockLocalWithBiometric(reason?: string): Promise<SecurityStatus> {
  return invoke<SecurityStatus>("unlock_with_biometric", { reason: reason ?? null });
}

/** 本地模式：开启或关闭本地保险库的生物认证解锁。 */
export function setLocalBiometric(enabled: boolean): Promise<SecurityStatus> {
  return invoke<SecurityStatus>("set_local_biometric", { enabled });
}

/** 服务器模式：列出当前账号所有已绑定的生物认证设备。 */
export function listServerBiometricDevices(): Promise<ServerBiometricDevice[]> {
  return webGet<ServerBiometricDevice[]>("account/biometric");
}

/** 服务器模式：吊销指定生物认证设备（或全部设备）。 */
export function revokeServerBiometricDevice(deviceId?: string, all = false): Promise<ServerBiometricDevice[]> {
  return webPost<ServerBiometricDevice[]>("account/biometric/revoke", all ? { all: true } : { device_id: deviceId });
}
