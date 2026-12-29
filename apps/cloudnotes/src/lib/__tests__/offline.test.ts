import type { SecurityStatus, WorkspaceSummary } from "@cloudnotes/shared-types";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { logoutCurrentSession, signInAgain } from "@/features/connection/ConnectionGate";
import { offlineLabel } from "@/features/connection/OfflineIndicator";
import { resumeOffline, useSecurityStore } from "@/stores/securityStore";
import { disconnect, remoteAddress, remoteSessionId, restoreRemoteAddress } from "../connection";
import { getPageTree, resolveBlobUrl, safeInvoke } from "../ipc";
import {
  currentReplica, lockOffline, openOffline, syncOffline, useOffline, usesReplica,
  type OfflineStatus,
} from "../offline";
import { SESSION_ENDED, setWebSession, webGet, webPost } from "../web";

const address = "https://notes.example.org";
const user = { id: "user", session_id: "session", username: "user", admin: false, totp: false, must_change: false, quota_mb: 0, used_bytes: 0 };
const security = { initialized: true, lock_state: "unlocked", pin_only: true, active_workspace_id: "ws" } as SecurityStatus;
const regular = { id: "ws", key_mode: "shared_master", is_locked: false } as WorkspaceSummary;
const privateSpace = { id: "private", key_mode: "independent_password", is_locked: true } as WorkspaceSummary;
const ready: OfflineStatus = {
  id: "cache", address, session: user.session_id, workspaces: [regular, privateSpace],
  ready: ["ws"], pin: true, pending: 0, conflicts: 0, changed: [], more: false, online: true,
};
const invoke = vi.fn();
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(accept => { resolve = accept; });
  return { promise, resolve };
}

describe("connected native replica", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("window", Object.assign(new EventTarget(), { __TAURI_INTERNALS__: { invoke } }));
    vi.stubGlobal("navigator", { userAgent: "Macintosh" });
    restoreRemoteAddress(address);
    setWebSession(user);
    invoke.mockImplementation(async (cmd: string) => {
      if (["offline_open", "offline_status", "offline_sync"].includes(cmd)) return ready;
      if (cmd === "remote_request") return { status: 200, body: "[]" };
      if (cmd === "offline_rpc") return ["local"];
    });
  });

  afterEach(async () => {
    await lockOffline(false);
    setWebSession(null);
    useSecurityStore.setState(useSecurityStore.getInitialState());
    await disconnect();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    invoke.mockReset();
  });

  it("only routes ordinary ready content to native storage and keeps management online", () => {
    const args = { input: { workspace_id: "ws" } };
    for (const cmd of ["update_page_meta", "ingest_attachment_bytes", "apply_checked_block_mutations", "update_database_row"]) {
      expect(usesReplica(ready, cmd, args)).toBe(true);
      expect(usesReplica({ ...ready, ready: [] }, cmd, args)).toBe(false);
      expect(usesReplica(ready, cmd, { input: { workspace_id: "private" } })).toBe(false);
    }
    for (const cmd of ["update_workspace", "purge_trash", "move_page_cross_workspace", "update_security_policy", "export_page_document"]) {
      expect(usesReplica(ready, cmd, args)).toBe(false);
    }
    expect(usesReplica(ready, "update_page_meta", { input: { ...args.input, is_node_locked: false } })).toBe(false);
    expect(usesReplica(ready, "search_workspace", { query: { workspace_ids: ["ws"] } })).toBe(true);
    expect(usesReplica(ready, "search_workspace", { query: { workspace_ids: ["ws", "private"] } })).toBe(false);
    expect(usesReplica(ready, "list_page_snapshots", { workspaceId: "ws" })).toBe(true);
    expect(usesReplica(ready, "save_page_draft", { workspaceId: "ws" })).toBe(true);
  });

  it("never announces a complete cache before the initial download finishes", () => {
    const label = (patch: Partial<OfflineStatus>) => offlineLabel({ ...ready, ...patch }, false, false, null);
    expect(label({ ready: [], more: true })).toContain("下载中");
    expect(label({ ready: [], online: false })).toContain("下载未完成");
    expect(label({ error: "无网络", online: false })).toContain("同步中断");
    expect(label({ more: true })).toBe("正在同步");
    expect(label({ workspaces: [privateSpace], ready: [] })).toContain("暂无");
    expect(label({ pending: 3 })).toContain("3 项待同步");
    expect(label({ pin: false })).toContain("设置本机 PIN");
    expect(label({ error: "SESSION_EXPIRED" })).toContain("重新登录");
    expect(label({})).toContain("离线可用");
  });

  it("switches to local only after the initial pages are complete and keeps cn-remote bindings", async () => {
    const first = { ...ready, more: true, ready: [] };
    invoke.mockResolvedValueOnce(first);
    await openOffline();
    expect(invoke).toHaveBeenCalledWith("offline_open", { address, session: "session", pin: null }, undefined);
    expect(await getPageTree("ws")).toEqual([]);
    invoke.mockResolvedValueOnce(first);
    await vi.advanceTimersByTimeAsync(0);
    expect(currentReplica()?.ready).toEqual([]);
    await vi.advanceTimersByTimeAsync(40);
    expect(await getPageTree("ws")).toEqual(["local"]);
    expect(invoke).toHaveBeenLastCalledWith("offline_rpc", {
      id: ready.id, cmd: "get_page_tree", args: { workspaceId: "ws" },
    }, undefined);
    expect(resolveBlobUrl("cn-blob://localhost/ws/blob")).toBe("cn-remote://localhost/session/ws/blob");
    expect(await getPageTree("private")).toEqual([]);
  });

  it("retains failed uploads, refuses destructive logout and retries incrementally", async () => {
    await openOffline();
    const offline = { ...ready, online: false, error: "无网络", pending: 2 };
    invoke.mockResolvedValueOnce(null).mockResolvedValueOnce(offline).mockResolvedValueOnce(offline);
    await safeInvoke("trash_page", { workspaceId: "ws", pageId: "page" });
    await vi.advanceTimersByTimeAsync(1000);
    expect(currentReplica()?.pending).toBe(2);
    await expect(logoutCurrentSession()).rejects.toThrow("待同步");
    expect(invoke.mock.calls.some(([name]) => name === "offline_forget")).toBe(false);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(currentReplica()?.pending).toBe(0);
    await logoutCurrentSession();
    const commands = invoke.mock.calls.map(([name]) => name);
    expect(commands.indexOf("offline_forget")).toBeLessThan(commands.indexOf("remote_request"));
    expect(currentReplica()).toBeNull();
  });

  it("does not replay rejected local mutations against the server", async () => {
    await openOffline();
    invoke.mockRejectedValueOnce("BlockConflict");
    await expect(safeInvoke("apply_checked_block_mutations", { input: { workspace_id: "ws" } })).rejects.toBe("BlockConflict");
    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(["offline_open", "offline_rpc"]);
  });

  it("restores an offline session without network login, pauses on HTTP 401 and preserves local data for reauthentication", async () => {
    setWebSession(null);
    await disconnect();
    const offline = { ...ready, online: false, pending: 4 };
    invoke.mockResolvedValueOnce({ user, status: offline, security });
    await resumeOffline(ready.id, "234567");
    expect(remoteAddress()).toBe(address);
    expect(remoteSessionId()).toBe(user.session_id);
    expect(useSecurityStore.getState().status?.lock_state).toBe("unlocked");
    expect(await getPageTree("ws")).toEqual(["local"]);
    await expect(webGet("devices")).rejects.toThrow("在线验证");
    const ended = vi.fn();
    window.addEventListener(SESSION_ENDED, ended);
    invoke.mockResolvedValueOnce({ status: 401, body: "{}" });
    await expect(webPost("activity")).rejects.toThrow("已失效");
    expect(currentReplica()?.error).toBe("SESSION_EXPIRED");
    expect(ended).not.toHaveBeenCalled();
    expect(await getPageTree("ws")).toEqual(["local"]);
    await signInAgain();
    expect(ended).toHaveBeenCalledOnce();
    expect(currentReplica()).toBeNull();
    expect(invoke.mock.calls.some(([name]) => name === "offline_forget")).toBe(false);
  });

  it("rejects stale sync and read results after local lock", async () => {
    await openOffline();
    const request = deferred<OfflineStatus>();
    const read = deferred<string[]>();
    invoke.mockReturnValueOnce(request.promise).mockReturnValueOnce(read.promise);
    const sync = syncOffline();
    const page = getPageTree("ws");
    await lockOffline();
    request.resolve(ready);
    read.resolve(["stale"]);
    await sync;
    await expect(page).rejects.toThrow("锁定");
    expect(useOffline.getState().status).toBeNull();
    expect(useOffline.getState().locked).toEqual({ id: ready.id, address, pin: true });
    expect(vi.getTimerCount()).toBe(0);
  });

  it("does not pass a session credential or PIN to offline_open on unencrypted LAN HTTP", async () => {
    restoreRemoteAddress("http://10.0.0.5:8080");
    await openOffline("123456");
    expect(invoke).not.toHaveBeenCalled();
    expect(useOffline.getState().failure).toContain("HTTPS");
  });
});
