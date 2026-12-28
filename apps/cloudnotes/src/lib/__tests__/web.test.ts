import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { exportVaultBackup, getPageTree, importTransfer, resolveBlobUrl, uploadAttachment } from "../ipc";
import {
  hasWebSession, loginWeb, logoutWeb, readLoginKey, resetWebPassword, SESSION_ENDED, setWebSession,
  startPasswordReset, startRecoveryLogin, VAULT_LOCKED, watchWebSession, webGet, webPost,
} from "../web";
import { useSecurityStore } from "../../stores/securityStore";

describe("Web client", () => {
  const http = vi.fn<typeof fetch>();
  const user = {
    session_id: "session-a", id: "a", username: "alice", admin: false, must_change: false,
    totp: true, quota_mb: 10, used_bytes: 0,
  };
  beforeEach(() => {
    vi.stubGlobal("fetch", http);
    vi.stubGlobal("window", new EventTarget());
    setWebSession(user);
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    http.mockReset();
    setWebSession(null);
    useSecurityStore.setState(useSecurityStore.getInitialState());
  });

  it("rejects plain HTTP, personal passwords and cross-account transfer uploads", async () => {
    const file = { name: "vault.cnote-transfer", size: 10 } as File;
    const code = "CN-MOVE-" + "a".repeat(32);
    Object.assign(window, { location: { origin: "http://server.example" } });
    await expect(importTransfer(file, code)).rejects.toThrow("HTTPS");
    Object.assign(window, { location: { origin: "https://server.example" } });
    await expect(importTransfer(file, "private-password")).rejects.toThrow("迁移码");
    let finish!: () => void;
    vi.stubGlobal("FileReader", class {
      result = "data:application/octet-stream;base64,TEST";
      onload!: () => void;
      readAsDataURL() { finish = this.onload; }
    });
    const pending = importTransfer(file, code);
    setWebSession({ ...user, session_id: "another" });
    finish();
    await expect(pending).rejects.toThrow("切换");
    expect(http).not.toHaveBeenCalled();
    http.mockResolvedValueOnce(Response.json({ workspace_id: "new" }));
    const next = importTransfer(file, code);
    finish();
    await expect(next).resolves.toEqual({ workspace_id: "new" });
    expect(http).toHaveBeenCalledWith("/api/rpc/import_transfer", expect.objectContaining({
      body: JSON.stringify({ input: { code, bytes_base64: "TEST" } }),
      headers: expect.objectContaining({ "X-CloudNotes-Session": "another" }),
    }));
  });
  it("checks the cookie without accepting a standalone Vite preview as a session", async () => {
    http.mockResolvedValueOnce(new Response(null, { status: 401 }))
      .mockResolvedValueOnce(Response.json(user))
      .mockResolvedValueOnce(new Response("<html>", { headers: { "Content-Type": "text/html" } }));
    expect(await hasWebSession()).toBe(false);
    expect(await hasWebSession()).toBe(true);
    await expect(hasWebSession()).rejects.toThrow("CloudNotes Web");
    expect(http).toHaveBeenCalledWith("/api/session", expect.objectContaining({ cache: "no-store" }));
  });

  it("posts the original IPC arguments using same-origin requests and the server header", async () => {
    http.mockResolvedValueOnce(Response.json([{ id: "page" }]));
    expect(await getPageTree("ws")).toEqual([{ id: "page" }]);
    expect(http).toHaveBeenCalledWith("/api/rpc/get_page_tree", expect.objectContaining({
      method: "POST",
      mode: "same-origin",
      redirect: "error",
      headers: { "Content-Type": "application/json", "X-CloudNotes": "1", "X-CloudNotes-Session": "session-a" },
      body: JSON.stringify({ workspaceId: "ws" }),
    }));
  });

  it("distinguishes bad login, revoked session and vault lock", async () => {
    const expired = vi.fn();
    const locked = vi.fn();
    window.addEventListener(SESSION_ENDED, expired);
    window.addEventListener(VAULT_LOCKED, locked);
    const error = { code: "ClientLocked", detail: { mode: "deep" } };
    http.mockResolvedValueOnce(new Response(null, { status: 401 }))
      .mockResolvedValueOnce(Response.json(error, { status: 423 }))
      .mockResolvedValueOnce(new Response(null, { status: 401 }))
      .mockResolvedValueOnce(Response.json({}));
    await expect(webPost("login", { password: "wrong" })).rejects.toThrow("用户名、密码或验证码错误");
    await expect(getPageTree("ws")).rejects.toEqual(error);
    expect(locked).toHaveBeenCalledOnce();
    expect(expired).not.toHaveBeenCalled();
    await expect(webPost("activity")).rejects.toThrow("登录已失效");
    expect(expired).toHaveBeenCalledOnce();
    await logoutWeb();
    expect(expired).toHaveBeenCalledTimes(2);
  });

  it("verifies a captcha and OTP before announcing a login to other tabs", async () => {
    setWebSession(null);
    const postMessage = vi.fn();
    const channel = class { postMessage = postMessage; close() {} };
    vi.stubGlobal("BroadcastChannel", channel);
    Object.assign(window, { BroadcastChannel: channel });
    const stopWatching = watchWebSession();
    const credentials = { username: "alice", password: "example", captcha_id: "abc", answer: "12" };
    const verification = { challenge: "one-time", code: "123456" };
    http.mockResolvedValueOnce(Response.json({ id: "abc", image: "image" }))
      .mockResolvedValueOnce(Response.json({ challenge: "one-time" }))
      .mockResolvedValueOnce(Response.json(user))
      .mockResolvedValueOnce(Response.json(user));
    try {
      expect(await webGet("captcha")).toEqual({ id: "abc", image: "image" });
      expect(await loginWeb(credentials)).toEqual({ challenge: "one-time", next_method: "totp" });
      expect(postMessage).not.toHaveBeenCalled();
      await expect(webGet("devices")).rejects.toThrow("请重新登录");
      expect(await loginWeb(verification)).toEqual(user);
      expect(postMessage).toHaveBeenCalledWith(SESSION_ENDED);
      expect(http.mock.calls.map(([url]) => url)).toEqual([
        "/api/captcha", "/api/login", "/api/login/verify", "/api/session",
      ]);
      expect(http.mock.calls[1][1]?.body).toBe(JSON.stringify(credentials));
      expect(http.mock.calls[2][1]?.body).toBe(JSON.stringify(verification));
      for (const [, init] of http.mock.calls) {
        expect(new Headers(init?.headers).has("X-CloudNotes-Session")).toBe(false);
      }
    } finally {
      stopWatching();
    }
  });

  it("accepts a single credential, supports email and verifies the session", async () => {
    setWebSession(null);
    const key = "cnk1_" + "a".repeat(64);
    expect(await readLoginKey(new File([key + "\n"], "login.cnkey"))).toBe(key);
    expect(await readLoginKey("  " + key)).toBe(key);
    await expect(readLoginKey("cnk1_bad")).rejects.toThrow(".cnkey");
    await expect(readLoginKey({ size: 257 } as File)).rejects.toThrow(".cnkey");
    const base = { username: "alice@example.test", captcha_id: "image", answer: "10" };
    for (const credentials of [
      { ...base, password: "password" }, { ...base, code: "001234" }, { username: "" as const, key },
    ]) {
      http.mockResolvedValueOnce(Response.json(user)).mockResolvedValueOnce(Response.json(user));
      expect(await loginWeb(credentials)).toEqual(user);
      expect(http.mock.calls.at(-2)).toEqual(["/api/login", expect.objectContaining({
        body: JSON.stringify(credentials), headers: { "X-CloudNotes": "1", "Content-Type": "application/json" },
      })]);
      expect(http.mock.calls.at(-1)?.[0]).toBe("/api/session");
    }
  });

  it("follows the server's next method in all six orders and only submits the requested credential", async () => {
    setWebSession(null);
    const base = { username: "alice@example.test", captcha_id: "image", answer: "10" };
    const key = "cnk1_" + "b".repeat(64);
    const first = {
      password: { ...base, password: "first" },
      totp: { ...base, code: "000001" },
      key: { username: "" as const, key },
    };
    const challenge = "pending";
    const second = {
      password: { challenge, password: "second" },
      totp: { challenge, code: "000002" },
      key: { challenge, key },
    };
    const methods = ["password", "totp", "key"] as const;
    for (const initial of methods) {
      for (const next_method of methods) {
        if (initial === next_method) continue;
        http.mockReset();
        http.mockResolvedValueOnce(Response.json({ challenge, next_method }))
          .mockResolvedValueOnce(Response.json(user)).mockResolvedValueOnce(Response.json(user));
        expect(await loginWeb(first[initial])).toEqual({ challenge, next_method });
        expect(http).toHaveBeenCalledOnce();
        await expect(webGet("admin/smtp")).rejects.toThrow("请重新登录");
        expect(await loginWeb(second[next_method])).toEqual(user);
        expect(http.mock.calls.map(([url]) => url)).toEqual(["/api/login", "/api/login/verify", "/api/session"]);
        expect(JSON.parse(String(http.mock.calls[0][1]?.body))).toEqual(first[initial]);
        expect(JSON.parse(String(http.mock.calls[1][1]?.body))).toEqual(second[next_method]);
      }
    }
  });

  it("rejects malformed login challenges and does not follow a third request for credentials", async () => {
    setWebSession(null);
    const key = "cnk1_" + "b".repeat(64);
    for (const response of [{ challenge: "" }, { challenge: "invalid", next_method: "other" }]) {
      http.mockResolvedValueOnce(Response.json(response));
      await expect(loginWeb({ username: "", key })).rejects.toThrow("无效的验证请求");
    }
    http.mockResolvedValueOnce(Response.json({ challenge: "unexpected", next_method: "password" }));
    await expect(loginWeb({ challenge: "pending", key })).rejects.toThrow("无效的验证请求");
    expect(http.mock.calls.map(([url]) => url)).not.toContain("/api/session");
  });

  it("requests a code for either reset method and preserves leading zeroes without opening a session", async () => {
    setWebSession(null);
    const username = "alice";
    for (const proof of [
      { username, method: "email" as const, email: "alice@example.test" },
      { username, method: "totp" as const, code: "001234" },
    ]) {
      http.mockResolvedValueOnce(Response.json({ challenge: "mail" })).mockResolvedValueOnce(Response.json({}));
      const { challenge } = await startPasswordReset(proof);
      const reset = { username, challenge, answer: "0012" };
      await resetWebPassword(reset);
      expect(http.mock.calls.at(-2)).toEqual(["/api/password/start", expect.objectContaining({ body: JSON.stringify(proof) })]);
      expect(http.mock.calls.at(-1)).toEqual(["/api/password/reset", expect.objectContaining({ body: JSON.stringify(reset) })]);
      await expect(webGet("account/security")).rejects.toThrow("请重新登录");
    }
    await expect(webPost("password/other")).rejects.toThrow("请重新登录");
    await expect(webGet("login/recovery")).rejects.toThrow("请重新登录");
  });

  it("accepts exactly three ordered recovery positions, verifies the cookie and leaves PIN unlock separate", async () => {
    setWebSession(null);
    for (const positions of [[0, 2, 3], [1, 2, 25], [1, 1, 2], [1, 3, 2], [1, 2], [1, 2, 3, 4]]) {
      http.mockResolvedValueOnce(Response.json({ challenge: "bad", positions }));
      await expect(startRecoveryLogin("alice")).rejects.toThrow("恢复词序号无效");
    }
    http.mockResolvedValueOnce(Response.json({ challenge: "test", positions: [1, 4, 24] }))
      .mockResolvedValueOnce(Response.json(user)).mockResolvedValueOnce(Response.json(user));
    const { challenge } = await startRecoveryLogin("alice");
    const credentials = { username: "alice", challenge, words: ["one", "four", "last"] };
    expect(await loginWeb(credentials)).toEqual(user);
    expect(http.mock.calls.slice(-3).map(([url]) => url)).toEqual([
      "/api/login/recovery/start", "/api/login/recovery", "/api/session",
    ]);
    expect(http.mock.calls.at(-2)?.[1]?.body).toBe(JSON.stringify(credentials));
    setWebSession(user);
    const status = { initialized: true, pin_only: true, lock_state: "deep_locked" };
    http.mockResolvedValueOnce(Response.json(status)).mockResolvedValueOnce(Response.json({ ...status, lock_state: "unlocked" }));
    const store = useSecurityStore.getState();
    expect(await store.refreshStatus()).toEqual(status);
    await store.unlockPin("001234");
    expect(http).toHaveBeenLastCalledWith("/api/rpc/unlock_with_pin", expect.objectContaining({
      headers: expect.objectContaining({ "X-CloudNotes-Session": user.session_id }),
      body: JSON.stringify({ pin: "001234" }),
    }));
  });

  it("passes a password retry delay to either login step without treating it as an IP ban", async () => {
    setWebSession(null);
    const delay = { code: "PasswordRetryCooldown", detail: { retry_after_sec: 5 } };
    const first = { username: "alice", password: "wrong", captcha_id: "abc", answer: "12" };
    const second = { challenge: "pending", password: "wrong" };
    for (const input of [first, second]) {
      http.mockResolvedValueOnce(Response.json(delay, { status: 429 }));
      await expect(loginWeb(input)).rejects.toEqual(delay);
    }
    for (const retry_after_sec of [0, -1, 1.5, 3601, "1", null]) {
      http.mockResolvedValueOnce(Response.json({ ...delay, detail: { retry_after_sec } }, { status: 429 }));
      await expect(loginWeb(first)).rejects.toThrow("请稍后重试");
    }
    expect(http.mock.calls.map(([url]) => url)).not.toContain("/api/session");
  });

  it("reports the shared IP cooldown without treating recovery failures as session expiry", async () => {
    const expired = vi.fn();
    window.addEventListener(SESSION_ENDED, expired);
    for (const path of ["login", "login/verify", "login/recovery/start", "login/recovery", "password/start", "password/reset"]) {
      http.mockResolvedValueOnce(Response.json(
        { code: "LockoutCooldown", detail: { retry_after_sec: 1800 } }, { status: 429 },
      )).mockResolvedValueOnce(new Response(null, { status: 401 }));
      await expect(webPost(path)).rejects.toThrow(/IP.*登录或找回密码.*30 分钟/);
      await expect(webPost(path)).rejects.toThrow();
    }
    expect(expired).not.toHaveBeenCalled();
  });

  it("never adopts another tab's cookie on a poll or accepts a late response from an old account", async () => {
    const other = { ...user, session_id: "session-b", id: "b" };
    http.mockResolvedValueOnce(Response.json(other)).mockResolvedValueOnce(Response.json([]));
    expect(await hasWebSession()).toBe(false);
    const devices = webGet("devices");
    expect(http).toHaveBeenLastCalledWith("/api/devices", expect.objectContaining({
      headers: expect.objectContaining({ "X-CloudNotes-Session": "session-a" }),
    }));
    setWebSession(other);
    await expect(devices).rejects.toThrow("登录会话已切换");
    http.mockResolvedValueOnce(Response.json(user)).mockResolvedValueOnce(Response.json(other));
    await expect(loginWeb({ challenge: "a", code: "123456" })).rejects.toThrow("无法保存登录会话");
  });

  it("honors quick and deep Web lock requests and the returned server state", async () => {
    const status = { initialized: true, lock_state: "unlocked" };
    http.mockResolvedValueOnce(Response.json(status))
      .mockResolvedValueOnce(Response.json({ ...status, lock_state: "quick_locked" }))
      .mockResolvedValueOnce(Response.json({ ...status, lock_state: "deep_locked" }));
    expect(await useSecurityStore.getState().refreshStatus()).toEqual(status);
    await useSecurityStore.getState().lock(false);
    expect(http).toHaveBeenLastCalledWith("/api/rpc/lock_client", expect.objectContaining({
      body: JSON.stringify({ deep: false }),
    }));
    expect(useSecurityStore.getState().status?.lock_state).toBe("quick_locked");
    await useSecurityStore.getState().lock(true);
    expect(http).toHaveBeenLastCalledWith("/api/rpc/lock_client", expect.objectContaining({
      body: JSON.stringify({ deep: true }),
    }));
    expect(useSecurityStore.getState().status?.lock_state).toBe("deep_locked");
  });

  it("resolves stored blob URIs for Web while leaving native URIs usable", () => {
    const uri = "cn-blob://localhost/ws/blob";
    expect(resolveBlobUrl(uri)).toBe("/api/blob/ws/blob");
    expect(resolveBlobUrl("http://cn-blob.localhost/ws/blob")).toBe("/api/blob/ws/blob");
    expect(resolveBlobUrl("https://example.org/image")).toBe("https://example.org/image");
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    vi.stubGlobal("navigator", { userAgent: "Macintosh" });
    expect(resolveBlobUrl(uri)).toBe(uri);
  });

  it("checks size before reading a Web attachment and sends base64 without a local path", async () => {
    await expect(uploadAttachment({ size: 16 * 1024 * 1024 + 1 } as File, "ws", "page"))
      .rejects.toThrow("16 MiB");
    expect(http).not.toHaveBeenCalled();
    vi.stubGlobal("FileReader", class {
      result = "data:text/plain;base64,YWJj";
      onload?: () => void;
      readAsDataURL() { this.onload?.(); }
    });
    http.mockResolvedValueOnce(Response.json({ id: "att" }));
    await uploadAttachment(new File(["abc"], "notes.txt", { type: "text/plain" }), "ws", "page");
    const [url, options] = http.mock.calls[0];
    expect(url).toEqual("/api/rpc/ingest_attachment_bytes");
    expect(JSON.parse(String(options?.body))).toEqual({ input: {
      workspace_id: "ws", page_id: "page", block_id: null,
      original_name: "notes.txt", mime_type: "text/plain", bytes_base64: "YWJj",
    } });
  });

  it("downloads the export payload without keeping the attachment bytes in UI state", async () => {
    const metadata = {
      output_path: "cloudnotes.cnote-vault", pages_exported: 1, attachments_exported: 0, bytes_written: 3,
    };
    const link = { click: vi.fn(), download: "", href: "" };
    const revokeObjectURL = vi.fn();
    vi.stubGlobal("document", { createElement: () => link });
    vi.stubGlobal("URL", { createObjectURL: () => "blob:test", revokeObjectURL });
    vi.stubGlobal("window", { setTimeout: (callback: () => void) => callback() });
    http.mockResolvedValueOnce(Response.json({ ...metadata, bytes_base64: "YWJj" }));
    const result = await exportVaultBackup({ workspace_id: "ws", output_file_path: "" });
    expect(result).toEqual(metadata);
    expect(link.download).toBe(metadata.output_path);
    expect(link.click).toHaveBeenCalledOnce();
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:test");
  });
});
