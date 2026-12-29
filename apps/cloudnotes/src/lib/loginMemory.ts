import { invoke } from "@tauri-apps/api/core";
import { remoteAddress } from "./connection";
import { indexedStore } from "./indexedStore";
import type { LoginMethod, WebSessionUser, WebUser } from "./web";

// Browser storage is already origin-scoped. Native WebViews share one origin across servers.
const slot = (address: string | null) => "cloudnotes.lastLogin.v1:" + (address ?? "web");
const withKeys = indexedStore("cloudnotes.login", "keys");

export interface LastLogin {
  address: string | null;
  id: string;
  username: string;
  identifier: string;
  keyEmail?: string;
  method: LoginMethod;
  hasKey: boolean;
}

export function lastLogin(address = remoteAddress()): LastLogin | undefined {
  try {
    const item = JSON.parse(window.localStorage.getItem(slot(address)) ?? "null");
    if (!item || typeof item.id !== "string" || !item.id ||
        typeof item.username !== "string" || !item.username || typeof item.identifier !== "string" ||
        !["password", "key", "totp"].includes(item.method)) return;
    return { address, id: item.id, username: item.username, identifier: item.identifier,
      keyEmail: typeof item.keyEmail === "string" ? item.keyEmail : undefined,
      method: item.method, hasKey: item.hasKey === true };
  } catch { return; }
}

function writeLogin({ address, ...info }: LastLogin) {
  window.localStorage.setItem(slot(address), JSON.stringify(info));
}

export function watchLogin(address: string | null, onChange: (current?: LastLogin) => void) {
  const changed = (event: StorageEvent) => {
    if (event.key === null || event.key === slot(address)) onChange(lastLogin(address));
  };
  window.addEventListener("storage", changed);
  return () => window.removeEventListener("storage", changed);
}

export function canRememberKey() {
  try {
    return !!remoteAddress() || !!(window.isSecureContext && globalThis.crypto?.subtle && globalThis.indexedDB);
  } catch { return false; }
}

interface SealedKey {
  wrappingKey: CryptoKey;
  iv: Uint8Array<ArrayBuffer>;
  ciphertext: ArrayBuffer;
}

const utf8 = new TextEncoder();
const context = (id: string) => utf8.encode(JSON.stringify(["cn-login-v1", window.location.origin, id]));

async function saveKey(address: string | null, user: WebSessionUser, key: string) {
  if (address) {
    await invoke("remote_update_login_key", { address, user: user.id, session: user.session_id, key });
    return;
  }
  if (!canRememberKey()) throw new Error("需要安全的浏览器存储。");
  const wrappingKey = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const raw = utf8.encode(key);
  const ciphertext = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: context(user.id) }, wrappingKey, raw,
  ).finally(() => raw.fill(0));
  await withKeys<void>("readwrite", store => { store.put({ wrappingKey, iv, ciphertext }, user.id); });
}

/** The native transport attaches its own key, without exposing the stored secret to JS. */
export async function savedKeyProof(saved: LastLogin) {
  const current = lastLogin();
  if (!current?.hasKey || current.address !== saved.address || current.id !== saved.id) {
    throw new Error("服务器或账号已切换，请重新登录。");
  }
  if (saved.address) return { nativeUser: saved.id };
  try {
    const record = await withKeys<SealedKey>("readonly", (store, set) => {
      const request = store.get(saved.id);
      request.onsuccess = () => set(request.result);
    });
    const raw = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: record.iv, additionalData: context(saved.id) }, record.wrappingKey, record.ciphertext,
    );
    try { return { key: new TextDecoder().decode(raw) }; }
    finally { new Uint8Array(raw).fill(0); }
  } catch {
    throw new Error("无法读取本机登录密钥，请重新导入。");
  }
}

async function removeKey(saved: LastLogin) {
  if (saved.address) {
    await invoke("remote_update_login_key", { address: saved.address, user: saved.id, session: null, key: null });
  } else {
    await withKeys<void>("readwrite", store => { store.delete(saved.id); });
  }
}

export async function forgetLogin(address = remoteAddress(), keyOnly = false, expectedId?: string) {
  const saved = lastLogin(address);
  if (expectedId && saved?.id !== expectedId) throw new Error("登录账号已切换，请刷新后重试。");
  if (saved?.hasKey) await removeKey(saved);
  if (lastLogin(address)?.id !== saved?.id) return;
  if (keyOnly && saved) writeLogin({ ...saved, hasKey: false, keyEmail: undefined });
  else window.localStorage.removeItem(slot(address));
}

/** Only called after all factors and the session read-back have succeeded.
 * A null key explicitly opts out. Undefined preserves a saved key for the same account. */
export async function rememberLogin(user: WebSessionUser, method: LoginMethod, identifier: string, key?: string | null) {
  const address = remoteAddress();
  const previous = lastLogin(address);
  const keep = previous?.hasKey && previous.id === user.id && key === undefined && user.has_key !== false;
  const info: LastLogin = {
    address, id: user.id, username: user.username,
    identifier: user.email && identifier.toLowerCase() === user.email.toLowerCase() ? user.email : user.username,
    method, hasKey: !!keep, keyEmail: keep ? user.email ?? undefined : undefined,
  };
  try {
    if (previous?.hasKey && !keep && (!key || previous.id !== user.id)) {
      await removeKey(previous).catch(() => {});
    }
    // Check storage permission before writing a new credential.
    writeLogin(info);
    if (key) {
      await saveKey(address, user, key);
      if (lastLogin(address)?.id !== user.id) {
        await removeKey(info);
        return false;
      }
      writeLogin({ ...info, hasKey: true, keyEmail: user.email ?? undefined });
    }
    return true;
  } catch {
    // Storage can be blocked by the browser or OS. A valid login must still proceed.
    if (key && lastLogin(address)?.id === user.id) await removeKey(info).catch(() => {});
    return false;
  }
}

export async function updateRememberedAccount(user: WebUser, rotated = false) {
  const saved = lastLogin();
  if (!saved || user.id !== saved.id) return;
  const dropKey = saved.hasKey && (rotated || user.has_key === false || user.login_methods?.includes("key") === false);
  const info = {
    ...saved, username: user.username,
    identifier: saved.identifier === user.email ? saved.identifier : user.username,
    hasKey: saved.hasKey && !dropKey,
    keyEmail: saved.hasKey && !dropKey ? user.email ?? undefined : undefined,
  };
  if (user.login_methods && !user.login_methods.includes(info.method)) info.method = user.login_methods[0] ?? "password";
  try {
    writeLogin(info);
    if (dropKey) await removeKey(saved);
  } catch { /* A successful server-side change must still take effect. */ }
}
