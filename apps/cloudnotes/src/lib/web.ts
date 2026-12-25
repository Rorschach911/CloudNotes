import type { AppError, ExportResult } from "@cloudnotes/shared-types";

export const SESSION_ENDED = "cloudnotes:session-ended";
export const VAULT_LOCKED = "cloudnotes:vault-locked";

// Only send lifecycle notifications to other tabs. Never broadcast user content or credentials.
let lifecycleChannel: BroadcastChannel | undefined;

export function watchWebSession(): () => void {
  if (!window.BroadcastChannel) return () => {};
  lifecycleChannel = new BroadcastChannel("cloudnotes-web");
  lifecycleChannel.onmessage = ({ data }) => {
    if (data === SESSION_ENDED || data === VAULT_LOCKED) window.dispatchEvent(new Event(data));
  };
  return () => {
    lifecycleChannel?.close();
    lifecycleChannel = undefined;
  };
}

export async function hasWebSession(): Promise<boolean> {
  const response = await fetch("/api/session", {
    mode: "same-origin", cache: "no-store", redirect: "error",
  });
  if (response.status === 401) return false;
  // A standalone Vite preview may serve index.html for missing endpoints.
  if (!response.ok || response.headers.get("content-type")?.includes("text/html")) {
    throw new Error("无法连接 CloudNotes Web 服务，请检查部署地址。");
  }
  return true;
}

export async function webPost<T>(path: string, body: unknown = {}): Promise<T> {
  const response = await fetch("/api/" + path, {
    method: "POST",
    mode: "same-origin",
    redirect: "error",
    cache: "no-store",
    headers: { "Content-Type": "application/json", "X-CloudNotes": "1" },
    body: JSON.stringify(body),
  });
  if (response.status === 401) {
    if (path === "login") throw new Error("访问口令错误，请重新输入。");
    window.dispatchEvent(new Event(SESSION_ENDED));
    throw new Error("登录已失效，请重新输入访问口令。");
  }
  if (!response.ok) {
    const error: AppError | null = await response.json().catch(() => null);
    if (error?.code === "ClientLocked") window.dispatchEvent(new Event(VAULT_LOCKED));
    if (response.status === 429) throw new Error("尝试次数过多，请稍后重试。");
    if (error?.code) throw error;
    throw new Error(`服务器请求失败（HTTP ${response.status}）。`);
  }
  if (path === "rpc/lock_client" || path === "login") lifecycleChannel?.postMessage(VAULT_LOCKED);
  if (path === "logout") lifecycleChannel?.postMessage(SESSION_ENDED);
  return response.json();
}

export async function logoutWeb(): Promise<void> {
  await webPost("logout");
  window.dispatchEvent(new Event(SESSION_ENDED));
}

export async function downloadWebExport(cmd: string, input: unknown): Promise<ExportResult> {
  const { bytes_base64, ...result } = await webPost<ExportResult & { bytes_base64: string }>(
    "rpc/" + cmd, { input },
  );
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
