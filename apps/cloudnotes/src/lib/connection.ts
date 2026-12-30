import { invoke } from "@tauri-apps/api/core";
import { requestAndroidNetwork } from "./androidNetwork";

const KEY = "cloudnotes.connections.v1";
const DEVICE_KEY = "cloudnotes.deviceId.v1";
export interface Preferences { servers: string[]; auto: "local" | "server" | null }
let origin: string | null = null;
let session: string | null = null;

function browserDeviceId(): string | null {
  try {
    if (typeof window === "undefined" || !window.localStorage) return null;
    const saved = window.localStorage.getItem(DEVICE_KEY);
    if (saved && /^[a-zA-Z0-9_-]{16,64}$/.test(saved)) return saved;
    const bytes = new Uint8Array(16);
    if (globalThis.crypto?.getRandomValues) {
      globalThis.crypto.getRandomValues(bytes);
    } else {
      return null;
    }
    const id = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
    window.localStorage.setItem(DEVICE_KEY, id);
    return id;
  } catch {
    return null;
  }
}

export function nativeShell() {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}
export const remoteAddress = () => origin;
export const remoteSessionId = () => session;
// offline_unlock restores the same endpoint in the native client.
export function restoreRemoteAddress(address: string) { origin = address; }
export function bindRemoteSession(id: string | null) { session = origin ? id : null; }

export function preferences(): Preferences {
  try {
    const prefs = JSON.parse(window.localStorage.getItem(KEY) || "{}");
    const servers: string[] = Array.isArray(prefs.servers)
      ? prefs.servers.filter((v: unknown) => {
        if (typeof v !== "string" || v.length > 2048 || !/^https?:\/\//.test(v)) return false;
        try { return new URL(v).origin === v; } catch { return false; }
      }) : [];
    return { servers, auto: prefs.auto === "local" ? "local" : prefs.auto === "server" && servers.length ? "server" : null };
  } catch {
    return { servers: [], auto: null };
  }
}

export function savePreferences(value: Preferences) {
  window.localStorage.setItem(KEY, JSON.stringify({ servers: value.servers, auto: value.auto }));
}

export async function connect(address: string, activate: boolean): Promise<string> {
  await requestAndroidNetwork(address.trim());
  try {
    const normalized = await invoke<string>("remote_connect", { address: address.trim(), activate });
    if (activate) {
      origin = normalized;
      session = null;
    }
    return normalized;
  } catch (cause) {
    throw new Error(String(cause));
  }
}

export async function disconnect() {
  await invoke("remote_disconnect");
  origin = null;
  session = null;
}

// Always load the bundled UI. Only the Rust client can attach the in-memory
// HttpOnly cookie, and only to the selected CloudNotes origin.
export async function serverFetch(path: string, init: RequestInit, savedKeyUser?: string): Promise<Response> {
  if (savedKeyUser && !origin) throw new Error("服务器连接已切换，请重新登录。");
  if (!origin) {
    const devId = browserDeviceId();
    if (devId) {
      const headers = new Headers(init.headers);
      headers.set("X-CloudNotes-Device", devId);
      return fetch("/api/" + path, { ...init, headers });
    }
    return fetch("/api/" + path, init);
  }
  const address = origin;
  const id = session;
  const { status, body } = await invoke<{status: number; body: string}>("remote_request", {
    address, path, body: init.body ?? null, session: id,
    ...(savedKeyUser && { savedKeyUser }),
  });
  if (origin !== address || session !== id) throw new Error("连接或账号已切换。");
  return new Response(body, { status, headers: { "Content-Type": "application/json" } });
}

export function remoteBlob(uri: string): string {
  const match = /^(?:cn-blob:\/\/localhost|https?:\/\/cn-blob\.localhost|\/api\/blob)\/([\w-]+\/[\w-]+)$/.exec(uri);
  if (!match) return /^(?:cn-blob:|https?:\/\/cn-blob\.localhost)/i.test(uri) ? "" : uri;
  if (!session) return "";
  // convertFileSrc encodes all slashes, preserve the three distinct path components.
  const windowsAndroid = /Windows|Android/.test(navigator.userAgent);
  const host = windowsAndroid ? window.location.protocol + "//cn-remote.localhost" : "cn-remote://localhost";
  return host + "/" + session + "/" + match[1];
}
