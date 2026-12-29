import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { disconnect, remoteAddress, restoreRemoteAddress } from "../connection";
import { canRememberKey, forgetLogin, lastLogin, rememberLogin, savedKeyProof, updateRememberedAccount } from "../loginMemory";
import { loginWeb, type WebSessionUser } from "../web";

// Use real Web Crypto and structured cloning, substituting only the IDB transactions in Node.
type KeyRecord = { wrappingKey: CryptoKey; ciphertext: ArrayBuffer };
const records = vi.hoisted(() => new Map<string, KeyRecord>());
vi.mock("../indexedStore", () => ({
  indexedStore: () => async (_mode: string, run: (store: IDBObjectStore, set: (value: unknown) => void) => void) => {
    let result: unknown;
    const store = {
      put(value: KeyRecord, id: string) { records.set(id, structuredClone(value)); },
      delete(id: string) { records.delete(id); },
      get(id: string) {
        return { result: structuredClone(records.get(id)), set onsuccess(fn: () => void) { fn(); } };
      },
    };
    run(store as unknown as IDBObjectStore, value => { result = value; });
    return result;
  },
}));

const user: WebSessionUser = {
  id: "a", username: "alice", email: "alice@example.org", session_id: "session-a", has_key: true,
  login_methods: ["key", "password"], admin: false, must_change: false, totp: false, used_bytes: 0, quota_mb: 0,
};
const key = "cnk1_" + "a".repeat(64);
const preferences = new Map<string, string>();
const invoke = vi.fn();
const http = vi.fn();

describe("last successful login", () => {
  beforeEach(() => {
    vi.stubGlobal("window", {
      location: { origin: "https://notes.example.org" }, isSecureContext: true,
      localStorage: {
        getItem: (name: string) => preferences.get(name) ?? null,
        setItem: (name: string, value: string) => preferences.set(name, value),
        removeItem: (name: string) => preferences.delete(name),
      },
    });
    vi.stubGlobal("indexedDB", {});
    vi.stubGlobal("fetch", http);
  });
  afterEach(async () => {
    if (remoteAddress()) await disconnect();
    vi.unstubAllGlobals();
    preferences.clear();
    records.clear();
    invoke.mockReset();
    http.mockReset();
  });

  it("remembers the verified email, follows renames and tolerates unavailable storage", async () => {
    await rememberLogin(user, "password", "ALICE@example.org");
    expect(lastLogin()?.identifier).toBe(user.email);
    await updateRememberedAccount({ ...user, email: null, username: "renamed" });
    expect(lastLogin()?.identifier).toBe("renamed");
    expect(JSON.stringify([...preferences])).not.toContain(user.session_id);
    window.localStorage.getItem = () => { throw new Error("denied"); };
    window.localStorage.setItem = () => { throw new Error("denied"); };
    expect(lastLogin()).toBeUndefined();
    expect(await rememberLogin(user, "key", "", key)).toBe(false);
    expect(records.size).toBe(0);
  });

  it("protects the imported key and sends it only in the selected login step", async () => {
    expect(await rememberLogin(user, "key", "", key)).toBe(true);
    const savedKey = lastLogin()!;
    expect(savedKey).toMatchObject({ identifier: "alice", method: "key", hasKey: true, keyEmail: user.email });
    expect(JSON.stringify([...preferences])).not.toContain(key);
    const record = records.get(user.id)!;
    expect(record.wrappingKey.extractable).toBe(false);
    expect(new TextDecoder().decode(record.ciphertext)).not.toContain(key);
    http.mockResolvedValueOnce(Response.json(user)).mockResolvedValueOnce(Response.json(user));
    expect(await loginWeb({ challenge: "pending", savedKey })).toEqual(user);
    expect(http.mock.calls[0][0]).toBe("/api/login/verify");
    expect(JSON.parse(http.mock.calls[0][1].body)).toEqual({ challenge: "pending", key });
    Object.assign(window.location, { origin: "https://other.example.org" });
    await expect(savedKeyProof(savedKey)).rejects.toThrow("重新导入");
    await forgetLogin(null, true);
    expect(lastLogin()?.hasKey).toBe(false);
    expect(records.size).toBe(0);
    await expect(loginWeb({ username: "", savedKey })).rejects.toThrow("已切换");
    expect(http).toHaveBeenCalledTimes(2);
  });

  it("removes old credentials on rotation, opt-out and account changes", async () => {
    await rememberLogin(user, "key", "", key);
    await updateRememberedAccount(user, true);
    expect(records.size).toBe(0);
    await rememberLogin(user, "key", "", key);
    await rememberLogin(user, "key", "", null);
    expect(records.size).toBe(0);
    await rememberLogin(user, "key", "", key);
    await rememberLogin({ ...user, id: "b", username: "bob" }, "password", "bob");
    expect(records.size).toBe(0);
    expect(lastLogin()).toMatchObject({ username: "bob", hasKey: false });
    await expect(forgetLogin(null, false, user.id)).rejects.toThrow("已切换");
    expect(lastLogin()?.username).toBe("bob");
    await forgetLogin();
    expect(lastLogin()).toBeUndefined();
  });

  it("never falls back to plaintext browser storage", async () => {
    Object.assign(window, { isSecureContext: false });
    expect(await rememberLogin(user, "key", "", key)).toBe(false);
    expect(lastLogin()).toMatchObject({ username: "alice", hasKey: false });
    expect(records.size).toBe(0);
    expect(JSON.stringify([...preferences])).not.toContain(key);
  });

  it("keeps manual login available when the browser blocks access to IndexedDB", () => {
    Object.defineProperty(globalThis, "indexedDB", {
      configurable: true, get() { throw new DOMException("denied", "SecurityError"); },
    });
    expect(canRememberKey()).toBe(false);
  });

  it("does not mark an old key as loaded if replacing it failed", async () => {
    Object.assign(window, { __TAURI_INTERNALS__: { invoke } });
    restoreRemoteAddress("https://notes.example.org");
    await rememberLogin(user, "key", "", key);
    invoke.mockRejectedValueOnce(new Error("unavailable"));
    expect(await rememberLogin(user, "key", "", "cnk1_" + "b".repeat(64))).toBe(false);
    expect(lastLogin()).toMatchObject({ username: "alice", hasKey: false });
  });

  it("uses the native keyring for the matching server, including a second factor", async () => {
    const address = "http://192.168.1.5:8080";
    Object.assign(window, { __TAURI_INTERNALS__: { invoke } });
    restoreRemoteAddress(address);
    await rememberLogin(user, "key", "", key);
    expect(invoke).toHaveBeenCalledWith("remote_update_login_key",
      { address, user: "a", session: user.session_id, key }, undefined);
    const savedKey = lastLogin()!;
    invoke.mockClear().mockResolvedValue({ status: 200, body: JSON.stringify(user) });
    await loginWeb({ username: "", savedKey });
    await loginWeb({ challenge: "next", savedKey });
    expect(invoke.mock.calls[0][1]).toMatchObject({ savedKeyUser: "a", path: "login", body: '{"username":""}' });
    expect(invoke.mock.calls[2][1]).toMatchObject({ savedKeyUser: "a", path: "login/verify", body: '{"challenge":"next"}' });
    expect(JSON.stringify(invoke.mock.calls)).not.toContain(key);
    restoreRemoteAddress("https://other.example.org");
    expect(lastLogin()).toBeUndefined();
    await expect(loginWeb({ username: "", savedKey })).rejects.toThrow("已切换");
    await forgetLogin(address);
    expect(invoke).toHaveBeenLastCalledWith("remote_update_login_key",
      { address, user: "a", session: null, key: null }, undefined);
    expect(lastLogin(address)).toBeUndefined();
    expect(http).not.toHaveBeenCalled();
  });
});
