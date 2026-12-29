import { remoteAddress } from "@/lib/connection";
import { isTauriRuntime, safeInvoke, type PageDraft } from "@/lib/ipc";
import { currentReplica } from "@/lib/offline";

interface SealedDraft {
  id: string;
  iv: Uint8Array<ArrayBuffer>;
  ciphertext: ArrayBuffer;
}

const utf8 = new TextEncoder();
const storeName = "drafts";

async function withStore<T>(mode: IDBTransactionMode, run: (store: IDBObjectStore, set: (result: T) => void) => void) {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open("cloudnotes.recovery", 1);
    request.onupgradeneeded = () => request.result.createObjectStore(storeName);
    request.onblocked = () => reject(new Error("无法打开本机草稿缓存。"));
    request.onerror = () => reject(request.error);
    request.onsuccess = () => resolve(request.result);
  });
  try {
    return await new Promise<T>((resolve, reject) => {
      let value: T;
      const tx = db.transaction(storeName, mode);
      tx.oncomplete = () => resolve(value);
      tx.onabort = () => reject(tx.error ?? new Error("本机草稿事务失败。"));
      run(tx.objectStore(storeName), result => { value = result; });
    });
  } finally {
    db.close();
  }
}

/** Never persist a CryptoKey. The server releases only the dedicated
 * workspace cache key after login and unlock. AES-GCM binds each sealed
 * document to its source, workspace, page, pane and draft revision. */
export async function draftCipher(raw: number[], scope: string) {
  const bytes = Uint8Array.from(raw);
  raw.fill(0);
  const key = await crypto.subtle.importKey("raw", bytes, "AES-GCM", false, ["encrypt", "decrypt"])
    .finally(() => bytes.fill(0));
  const aad = (id: string) => utf8.encode(JSON.stringify([scope, id]));
  return {
    async seal(draft: PageDraft): Promise<SealedDraft> {
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const cleartext = utf8.encode(JSON.stringify(draft));
      const ciphertext = await crypto.subtle.encrypt(
        { name: "AES-GCM", iv, additionalData: aad(draft.id) }, key, cleartext,
      ).finally(() => cleartext.fill(0));
      return { id: draft.id, iv, ciphertext };
    },
    async open(record: SealedDraft): Promise<PageDraft> {
      const buffer = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: record.iv, additionalData: aad(record.id) }, key, record.ciphertext,
      );
      try {
        return JSON.parse(new TextDecoder().decode(buffer));
      } finally {
        new Uint8Array(buffer).fill(0);
      }
    },
  };
}

export async function openDraftCache(workspaceId: string, pageId: string, pane: string) {
  if (isTauriRuntime() || currentReplica()?.ready.includes(workspaceId)) return null;
  if (!globalThis.isSecureContext || !globalThis.crypto?.subtle || !globalThis.indexedDB) {
    throw new Error("本机离线草稿需要安全连接和浏览器存储权限。");
  }
  const origin = remoteAddress() || location.origin;
  const url = new URL(origin);
  if (url.protocol !== "https:" && !["localhost", "127.0.0.1", "[::1]"].includes(url.hostname)) {
    throw new Error("离线草稿需要 HTTPS 服务。");
  }
  const [keyId, raw] = await safeInvoke<[string, number[]]>("draft_cache_key", { workspaceId });
  const scope = JSON.stringify(["cn-draft-v1", origin, keyId, workspaceId, pageId, pane]);
  const cipher = await draftCipher(raw, scope);
  const address = await crypto.subtle.digest("SHA-256", utf8.encode(scope));
  return {
    async read() {
      const record = await withStore<SealedDraft | undefined>("readonly", (store, set) => {
        const request = store.get(address);
        request.onsuccess = () => set(request.result);
      });
      return record ? cipher.open(record) : null;
    },
    async write(draft: PageDraft) {
      const sealed = await cipher.seal(draft);
      await withStore<void>("readwrite", store => { store.put(sealed, address); });
    },
    async clear(id: string) {
      await withStore<void>("readwrite", store => {
        const request = store.get(address);
        request.onsuccess = () => {
          if (request.result?.id === id) store.delete(address);
        };
      });
    },
  };
}

export type DraftCache = Awaited<ReturnType<typeof openDraftCache>>;
