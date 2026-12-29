import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { connect, disconnect, preferences, remoteAddress, remoteSessionId, savePreferences } from "../connection";
import { isTauriRuntime, resolveBlobUrl, getPageTree, joinCloudWorkspace, restoreVaultBackup } from "../ipc";
import { loginWeb, setWebSession, webGet } from "../web";
import { logoutCurrentSession } from "@/features/connection/ConnectionGate";
import { registerEditor } from "../editorRegistry";
import type { BlockEditorHandle } from "@cloudnotes/editor";

const address = "http://192.168.1.50:8080";
const user = { id:"user", session_id:"demo", username:"test", admin:false, must_change:false, totp:false, used_bytes:0, quota_mb:0 };
const reply = (data: unknown) => ({status:200, body:JSON.stringify(data)});
const invoke = vi.fn();
describe("native mode selection", () => {
  beforeEach(() => {
    const data = new Map<string,string>();
    const localStorage = {getItem:(k:string)=>data.get(k)??null,setItem:(k:string,v:string)=>data.set(k,v)};
    vi.stubGlobal("window", Object.assign(new EventTarget(), { localStorage, location:{protocol:"http:"}, __TAURI_INTERNALS__:{invoke} }));
    vi.stubGlobal("navigator",{userAgent:"Macintosh"});
    vi.stubGlobal("fetch", vi.fn());
  });
  afterEach(async () => {
    setWebSession(null);
    await disconnect();
    vi.unstubAllGlobals();
    invoke.mockReset();
  });
  it("seals a local vault before leaving and keeps saved server addresses", async () => {
    const reload = vi.fn();
    Object.assign(window.location, { reload });
    savePreferences({ servers: [address], auto: "local" });
    await logoutCurrentSession();
    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(["lock_client", "remote_disconnect"]);
    expect(invoke.mock.calls[0][1]).toEqual({ deep: true });
    expect(preferences()).toEqual({ servers: [address], auto: null });
    expect(reload).toHaveBeenCalledOnce();
  });
  it("only logs out of a connected server after pending edits are saved", async () => {
    invoke.mockResolvedValueOnce(address);
    await connect(address, true);
    setWebSession(user);
    invoke.mockClear();
    const flushNow = vi.fn().mockRejectedValueOnce(new Error("unsaved")).mockResolvedValueOnce(undefined);
    const unregister = registerEditor({ key: "logout", pageId: "p", pane: "left", workspaceId: "ws",
      handle: { flushNow } as unknown as BlockEditorHandle });
    try {
      await expect(logoutCurrentSession()).rejects.toThrow("unsaved");
      expect(invoke).not.toHaveBeenCalled();
      invoke.mockResolvedValueOnce(reply({}));
      await logoutCurrentSession();
      expect(invoke).toHaveBeenCalledWith("remote_request", expect.objectContaining({
        address, path: "logout", session: user.session_id,
      }), undefined);
      expect(flushNow).toHaveBeenCalledTimes(2);
    } finally {
      unregister();
    }
  });
  it("only restores personal backups locally and defaults to an independent copy", async () => {
    invoke.mockResolvedValueOnce(["new", 2]);
    await expect(restoreVaultBackup("test.cnote-vault", "local")).resolves.toEqual({
      workspaceId: "new", blobsRestored: 2,
    });
    expect(invoke).toHaveBeenCalledWith("restore_vault_backup", {
      backupPath: "test.cnote-vault", password: "local", joinSync: false,
    }, undefined);
    invoke.mockResolvedValueOnce(address);
    await connect(address, true);
    invoke.mockClear();
    await expect(restoreVaultBackup("test.cnote-vault", "private", true)).rejects.toThrow("本地模式");
    expect(invoke).not.toHaveBeenCalled();
    expect(fetch).not.toHaveBeenCalled();
  });
  it("sends cloud join credentials exclusively to the unlocked local client", async () => {
    const input = {
      workspace_id: "01ABC", provider: "web_dav" as const, endpoint: "https://example.invalid/",
      bucket: null, region: null, prefix: "notes", username: "demo", access_key_id: null,
      password_or_secret: "provider-token", auto_sync_interval_secs: 60,
      wifi_only_attachments: true, lazy_attachments: true,
    };
    invoke.mockResolvedValueOnce({ pulled_ops: 7 });
    await expect(joinCloudWorkspace(input, "old password")).resolves.toEqual({ pulled_ops: 7 });
    expect(invoke).toHaveBeenCalledWith("join_cloud_workspace", { input, password: "old password" }, undefined);
    invoke.mockResolvedValueOnce(address);
    await connect(address, true);
    invoke.mockClear();
    await expect(joinCloudWorkspace(input, "old password")).rejects.toThrow("本地模式");
    expect(invoke).not.toHaveBeenCalled();
    expect(fetch).not.toHaveBeenCalled();
  });
  it("keeps probes separate and forgets addresses containing credentials", async () => {
    expect(isTauriRuntime()).toBe(true);
    invoke.mockResolvedValueOnce(address);
    await connect(address,false);
    expect(remoteAddress()).toBeNull();
    expect(isTauriRuntime()).toBe(true);
    savePreferences({servers:["https://user:pass@example.org","https://example.org?access=secret"],auto:"server"});
    expect(preferences()).toEqual({servers:[],auto:null});
    savePreferences({servers:[address,"https://example.org"],auto:"server"});
    expect(preferences().servers).toEqual([address,"https://example.org"]);
  });
  it("uses native transport for account, captcha, MFA, notes and scoped attachments", async () => {
    invoke.mockResolvedValueOnce(address);
    await connect(address,true);
    expect(isTauriRuntime()).toBe(false);
    expect(resolveBlobUrl("cn-blob://localhost/ws/id")).toBe("");
    invoke.mockResolvedValueOnce(reply({id:"captcha"})).mockResolvedValueOnce(reply({challenge:"pending"}))
      .mockResolvedValueOnce(reply(user)).mockResolvedValueOnce(reply(user)).mockResolvedValueOnce(reply([]));
    await webGet("captcha");
    await loginWeb({username:"test",password:"example",captcha_id:"captcha",answer:"1"});
    await loginWeb({challenge:"pending",code:"123456"});
    setWebSession(user);
    await getPageTree("ws");
    expect(invoke).toHaveBeenLastCalledWith("remote_request", {address,path:"rpc/get_page_tree",session:"demo",body:'{"workspaceId":"ws"}'}, undefined);
    expect(fetch).not.toHaveBeenCalled();
    expect(resolveBlobUrl("cn-blob://localhost/ws/id")).toBe("cn-remote://localhost/demo/ws/id");
    vi.stubGlobal("navigator",{userAgent:"Android"});
    expect(resolveBlobUrl("cn-blob://localhost/ws/id")).toBe("http://cn-remote.localhost/demo/ws/id");
    await disconnect();
    expect(remoteSessionId()).toBeNull();
    expect(isTauriRuntime()).toBe(true);
  });
  it("drops late replies when switching servers", async () => {
    invoke.mockResolvedValueOnce(address);
    await connect(address,true);
    setWebSession(user);
    let finish!: (data:unknown)=>void;
    invoke.mockReturnValueOnce(new Promise((resolve)=>{finish=resolve;}));
    const tree = getPageTree("ws");
    await disconnect();
    finish(reply([{title:"data from previous user"}]));
    await expect(tree).rejects.toThrow("切换");
  });
});
