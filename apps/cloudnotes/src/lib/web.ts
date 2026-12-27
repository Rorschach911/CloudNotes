import { bindRemoteSession, serverFetch } from "./connection";
import type { AppError, ExportResult } from "@cloudnotes/shared-types";

export interface WebUser {
  id: string;
  username: string;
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
let sessionGeneration = 0;
let lifecycleChannel: BroadcastChannel | undefined;

/** Lets delayed writes detect a logout or account switch without exposing a session ID. */
export const webSessionGeneration = () => sessionGeneration;

export function setWebSession(user: WebSessionUser | null) {
  if (sessionId !== (user?.session_id ?? null)) sessionGeneration++;
  sessionId = user?.session_id ?? null;
  bindRemoteSession(sessionId);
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

export async function loginWeb(credentials: { username: string; password: string; captcha_id: string; answer: string }
  | { challenge: string; code: string }): Promise<WebSessionUser | { challenge: string }> {
  const result = await webPost<WebSessionUser | { challenge: string }>(
    "challenge" in credentials ? "login/verify" : "login", credentials,
  );
  if ("challenge" in result) return result;
  const current = await readWebSession();
  if (!current || current.session_id !== result.session_id) {
    throw new Error("无法保存登录会话，请检查浏览器的 Cookie 设置和服务器的 HTTPS 配置。");
  }
  lifecycleChannel?.postMessage(SESSION_ENDED);
  return current;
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

async function webRequest<T>(path: string, method: "GET" | "POST", body?: unknown): Promise<T> {
  const login = path === "login" || path === "login/verify";
  const authenticated = !login && path !== "captcha";
  const expected = sessionId;
  const headers: Record<string, string> = { "X-CloudNotes": "1" };
  if (method === "POST") headers["Content-Type"] = "application/json";
  if (authenticated) {
    if (!expected) throw new Error("请重新登录。");
    headers["X-CloudNotes-Session"] = expected;
  }
  const response = await serverFetch(path, {
    ...options, method, headers, body: JSON.stringify(body),
  });
  const data = await response.json().catch(() => {
    if (response.ok) throw new Error("服务器返回了无效响应，请检查部署地址。");
    return null;
  });
  if (authenticated && expected !== sessionId) throw new Error("登录会话已切换。");
  if (response.status === 401) {
    if (login) throw new Error(path === "login" ? "用户名、密码或验证码错误。" : "二次认证失败，请重新登录。");
    window.dispatchEvent(new Event(SESSION_ENDED));
    throw new Error("登录已失效，请重新登录。");
  }
  if (!response.ok) {
    const error: AppError | null = data;
    if (error?.code === "ClientLocked") {
      window.dispatchEvent(new Event(error.detail.mode === "quick" ? VAULT_QUICK_LOCKED : VAULT_LOCKED));
    }
    if (response.status === 429) throw new Error("尝试次数过多，请稍后重试。");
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
