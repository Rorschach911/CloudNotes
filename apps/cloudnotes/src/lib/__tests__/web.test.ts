import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { exportVaultBackup, getPageTree, resolveBlobUrl, uploadAttachment } from "../ipc";
import { hasWebSession, logoutWeb, SESSION_ENDED, VAULT_LOCKED, webPost } from "../web";
import { useSecurityStore } from "../../stores/securityStore";

describe("Web client", () => {
  const http = vi.fn<typeof fetch>();
  beforeEach(() => {
    vi.stubGlobal("fetch", http);
    vi.stubGlobal("window", new EventTarget());
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    http.mockReset();
    useSecurityStore.setState(useSecurityStore.getInitialState());
  });

  it("checks the cookie without accepting a standalone Vite preview as a session", async () => {
    http.mockResolvedValueOnce(new Response(null, { status: 401 }))
      .mockResolvedValueOnce(Response.json({}))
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
      headers: { "Content-Type": "application/json", "X-CloudNotes": "1" },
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
    await expect(webPost("login", { password: "wrong" })).rejects.toThrow("访问口令错误");
    await expect(getPageTree("ws")).rejects.toEqual(error);
    expect(locked).toHaveBeenCalledOnce();
    expect(expired).not.toHaveBeenCalled();
    await expect(webPost("activity")).rejects.toThrow("登录已失效");
    expect(expired).toHaveBeenCalledOnce();
    await logoutWeb();
    expect(expired).toHaveBeenCalledTimes(2);
  });

  it("loads real vault status and always requests a deep lock on Web", async () => {
    const status = { initialized: true, lock_state: "unlocked" };
    http.mockResolvedValueOnce(Response.json(status))
      .mockResolvedValueOnce(Response.json({ ...status, lock_state: "deep_locked" }));
    expect(await useSecurityStore.getState().refreshStatus()).toEqual(status);
    await useSecurityStore.getState().lock(false);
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
