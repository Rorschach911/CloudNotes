import { bindRemoteSession, remoteAddress, serverFetch } from "./connection";
import { savedKeyProof, type LastLogin } from "./loginMemory";
import { currentReplica, needsLogin, pauseOffline, useOffline } from "./offline";
import type { AppError, ExportResult } from "@cloudnotes/shared-types";

export type LoginMethod = "password" | "totp" | "key";

export interface WebUser {
  id: string;
  username: string;
  email?: string | null;
  login_methods?: LoginMethod[];
  has_key?: boolean;
  key_expires_at?: number | null;
  biometric_count?: number;
  admin: boolean;
  totp: boolean;
  must_change: boolean;
  quota_mb: number;
  used_bytes: number;
}

export interface WebSessionUser extends WebUser {
  session_id: string;
}

export const SESSION_ENDED = "cloudnotes:session-ended";
export const VAULT_LOCKED = "cloudnotes:vault-locked";
export const VAULT_QUICK_LOCKED = "cloudnotes:vault-quick-locked";

// Bind this tab's requests to the session opened here. Cookies alone can switch
// accounts when the same browser logs in on a different tab.
let sessionId: string | null = null;
let activeUser: WebSessionUser | null = null;
export const currentWebUser = () => activeUser;
let sessionGeneration = 0;
let lifecycleChannel: BroadcastChannel | undefined;

/** Lets delayed writes detect a logout or account switch without exposing a session ID. */
export const webSessionGeneration = () => sessionGeneration;

export function setWebSession(user: WebSessionUser | null) {
  if (sessionId !== (user?.session_id ?? null)) sessionGeneration++;
  activeUser = user;
  sessionId = user?.session_id ?? null;
  bindRemoteSession(sessionId);
}

/** 仅通知同源其他标签页会话已变更，绝不向当前页面自身的 BroadcastChannel 投递。 */
export function notifyOtherTabsSessionEnded() {
  lifecycleChannel?.postMessage(SESSION_ENDED);
}

// Only send lifecycle notifications to other tabs. Never broadcast user content or credentials.
export function watchWebSession(): () => void {
  if (!window.BroadcastChannel) return () => {};
  lifecycleChannel = new BroadcastChannel("cloudnotes-web");
  lifecycleChannel.onmessage = ({ data }) => {
    if (data === SESSION_ENDED || data === VAULT_LOCKED || data === VAULT_QUICK_LOCKED) {
      window.dispatchEvent(new Event(data));
    }
  };
  return () => {
    lifecycleChannel?.close();
    lifecycleChannel = undefined;
  };
}

const options: RequestInit = { mode: "same-origin", cache: "no-store", redirect: "error" };

export async function readWebSession(): Promise<WebSessionUser | null> {
  const response = await serverFetch("session", options);
  if (response.status === 401) return null;
  // A standalone Vite preview may serve index.html for missing endpoints.
  if (!response.ok || response.headers.get("content-type")?.includes("text/html")) {
    throw new Error("无法连接 CloudNotes Web 服务，请检查部署地址。");
  }
  const user = await response.json();
  if (!user?.session_id) throw new Error("服务器返回了无效会话，请检查 CloudNotes 版本。");
  return user;
}

export async function hasWebSession(): Promise<boolean> {
  const current = await readWebSession();
  return current !== null && current.session_id === sessionId;
}

type PasswordProof = { password: string; code?: never; key?: never };
type AuthenticatorProof = { code: string; password?: never; key?: never };
type KeyProof = { key: string; password?: never; code?: never };
type LoginCredentials =
  | ({ username: "" } | { challenge: string }) & { savedKey: LastLogin }
  | ({ username: string; captcha_id: string; answer: string } & (PasswordProof | AuthenticatorProof))
  | ({ username: "" } & KeyProof)
  | ({ challenge: string } & (PasswordProof | AuthenticatorProof | KeyProof))
  | { username: string; challenge: string; words: string[] };

export interface LoginChallenge {
  challenge: string;
  next_method: LoginMethod;
}

export async function loginWeb(credentials: LoginCredentials): Promise<WebSessionUser | LoginChallenge> {
  let body: unknown = credentials;
  let nativeUser: string | undefined;
  if ("savedKey" in credentials) {
    const { savedKey, ...step } = credentials;
    const proof = await savedKeyProof(savedKey);
    nativeUser = proof.nativeUser;
    body = nativeUser ? step : { ...step, key: await readLoginKey(proof.key ?? "") };
    if (remoteAddress() !== savedKey.address) throw new Error("服务器连接已切换，请重新登录。");
  }
  const result = await webRequest<WebSessionUser | { challenge: string; next_method?: LoginMethod }>(
    "words" in credentials ? "login/recovery" : "challenge" in credentials ? "login/verify" : "login",
    "POST", body, nativeUser,
  );
  if ("challenge" in result) {
    // Older servers only issued a challenge for password followed by Authenticator.
    const { challenge, next_method = "totp" } = result;
    if ("challenge" in credentials || typeof challenge !== "string" || !challenge ||
        !["password", "totp", "key"].includes(next_method)) {
      throw new Error("服务器返回了无效的验证请求，请重新登录。");
    }
    return { challenge, next_method };
  }
  const current = await readWebSession();
  if (!current || current.session_id !== result.session_id) {
    throw new Error("无法保存登录会话，请检查浏览器的 Cookie 设置和服务器的 HTTPS 配置。");
  }
  lifecycleChannel?.postMessage(SESSION_ENDED);
  return current;
}

export async function readLoginKey(source: File | string) {
  const invalid = "请导入有效的 .cnkey 文件或粘贴完整的登录密钥。";
  if (typeof source !== "string" && source.size > 256) throw new Error(invalid);
  const key = (typeof source === "string" ? source : await source.text()).trim();
  if (!/^cnk1_[0-9a-f]{64}$/.test(key)) throw new Error(invalid);
  return key;
}

export interface RecoveryChallenge { challenge: string; positions: number[] }

export async function startRecoveryLogin(username: string) {
  const result = await webPost<RecoveryChallenge>("login/recovery/start", { username });
  const positions = result?.positions;
  if (!result?.challenge || !Array.isArray(positions) || positions.length !== 3 ||
      !positions.every((n, i) => Number.isInteger(n) && n <= 24 && n > (positions[i - 1] ?? 0))) {
    throw new Error("恢复词序号无效，请重新获取。");
  }
  return result;
}

type PasswordResetProof = { username: string } & (
  | { method: "email"; email: string }
  | { method: "totp"; code: string }
);

export async function startPasswordReset(input: PasswordResetProof) {
  const result = await webPost<{ challenge: string }>("password/start", input);
  if (!result?.challenge) throw new Error("未能获取邮箱验证码，请重试。");
  return result;
}

export function resetWebPassword(input: { username: string; challenge: string; answer: string }) {
  return webPost("password/reset", input);
}

export function webGet<T>(path: string): Promise<T> {
  return webRequest(path, "GET");
}

export function webPost<T>(path: string, body: unknown = {}): Promise<T> {
  return webRequest(path, "POST", body);
}

export async function uploadTransfer(file: File, code: string, isSameServer: () => boolean) {
  const expected = sessionId;
  if (!expected) throw new Error("请重新登录。");
  const bytes_base64 = await fileBase64(file);
  if (expected !== sessionId || !isSameServer()) throw new Error("连接或账号已切换。");
  return webPost<{ workspace_id: string; blobs_restored: number }>("rpc/import_transfer", {
    input: { code, bytes_base64 },
  });
}

async function webRequest<T>(path: string, method: "GET" | "POST", body?: unknown, savedKeyUser?: string): Promise<T> {
  const authenticated = method === "GET"
    ? path !== "captcha"
    : !["login", "login/verify", "login/recovery", "login/recovery/start", "password/start", "password/reset"].includes(path);
  const expected = sessionId;
  const headers: Record<string, string> = { "X-CloudNotes": "1" };
  if (method === "POST") headers["Content-Type"] = "application/json";
  if (authenticated) {
    if (!expected) throw new Error("请重新登录。");
    const cache = currentReplica();
    if (cache && !["activity", "logout", "rpc/lock_client"].includes(path)) {
      if (needsLogin(cache)) throw new Error("此操作需要重新登录服务器。");
      if (!cache.online && useOffline.getState().localUnlock) throw new Error("此操作需要在线验证，请先恢复同步。");
    }
    headers["X-CloudNotes-Session"] = expected;
  }
  const response = await serverFetch(path, {
    ...options, method, headers, body: JSON.stringify(body),
  }, savedKeyUser);
  const data = await response.json().catch(() => {
    if (response.ok) throw new Error("服务器返回了无效响应，请检查部署地址。");
    return null;
  });
  if (authenticated && expected !== sessionId) throw new Error("登录会话已切换。");
  if (response.status === 401) {
    if (!authenticated) {
      if (path === "login") throw new Error("用户名、密码或验证码错误，请检查登录方式和密钥。");
      if (path === "login/verify") throw new Error("二次认证失败，请重新登录。");
      if (path.startsWith("login/recovery")) throw new Error("用户名或恢复词错误，请重新验证。");
      throw new Error("用户名、邮箱或验证码不匹配，请重新验证。");
    }
    if (path === "logout" || !pauseOffline("SESSION_EXPIRED")) window.dispatchEvent(new Event(SESSION_ENDED));
    throw new Error("登录已失效，请重新登录。");
  }
  if (!response.ok) {
    const error: AppError | null = data;
    if (error?.code === "ClientLocked") {
      const cache = currentReplica();
      if (cache && (useOffline.getState().localUnlock || needsLogin(cache))) pauseOffline("LOCKED");
      else window.dispatchEvent(new Event(error.detail.mode === "quick" ? VAULT_QUICK_LOCKED : VAULT_LOCKED));
    }
    if (response.status === 429) {
      if ((path === "login" || path === "login/verify") && error?.code === "PasswordRetryCooldown") {
        const seconds = error.detail?.retry_after_sec;
        if (Number.isInteger(seconds) && seconds > 0 && seconds <= 3600) throw error;
      }
      if (!authenticated && error?.code === "LockoutCooldown") {
        const seconds = error.detail.retry_after_sec;
        const wait = seconds >= 60 ? `${Math.ceil(seconds / 60)} 分钟` : `${seconds} 秒`;
        throw new Error(`当前 IP 已锁定，暂时无法登录或找回密码。请在 ${wait}后重试。`);
      }
      if (error?.code === "LockoutCooldown") throw error;
      throw new Error("尝试次数过多，请稍后重试。");
    }
    if (error?.code) throw error;
    throw new Error(`服务器请求失败（HTTP ${response.status}）。`);
  }
  if (response.headers.get("content-type")?.includes("text/html")) {
    throw new Error("无法连接 CloudNotes Web 服务，请检查部署地址。");
  }
  if (path === "rpc/lock_client") {
    lifecycleChannel?.postMessage(data?.lock_state === "quick_locked" ? VAULT_QUICK_LOCKED : VAULT_LOCKED);
  }
  if (path === "logout") lifecycleChannel?.postMessage(SESSION_ENDED);
  return data;
}

export async function logoutWeb(): Promise<void> {
  await webPost("logout");
  window.dispatchEvent(new Event(SESSION_ENDED));
}

export async function downloadWebExport(cmd: string, input: unknown): Promise<ExportResult> {
  const { bytes_base64, ...result } = await webPost<ExportResult & { bytes_base64: string }>(
    "rpc/" + cmd, { input },
  );
  if ("__TAURI_INTERNALS__" in window) {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("remote_save_file", { name: result.output_path, bytesBase64: bytes_base64 });
    return result;
  }
  const data = atob(bytes_base64);
  const bytes = new Uint8Array(data.length);
  for (let i = 0; i < data.length; i++) bytes[i] = data.charCodeAt(i);
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([bytes], { type: "application/octet-stream" }));
  link.download = result.output_path;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
  return result;
}

export function fileBase64(file: File): Promise<string> {
  if (file.size > 16 * 1024 * 1024) throw new Error("网页版单个附件大小上限为 16 MiB。");
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).split(",")[1]);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}

// Keep the printout scoped to one document, even when split view is active.
export function printWebPage(page: HTMLElement | null) {
  if (!page) return;
  page.setAttribute("data-cn-print", "");
  window.addEventListener("afterprint", () => page.removeAttribute("data-cn-print"), { once: true });
  window.print();
}
