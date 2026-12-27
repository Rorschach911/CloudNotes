import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { webSessionGeneration, type LoginMethod, type WebUser } from "@/lib/web";
import { AccountPanel } from "./AccountPanel";
import { Users } from "./Administration";
import { LoginKey, saveLoginKey } from "./LoginKey";
import { LoginMethods, validSelection } from "./LoginMethods";
import { Authenticator } from "./PersonalAccount";
import { SecurityAlert, SecurityLog } from "./SecurityAlert";
import { SecurityPolicy } from "./SecurityPolicy";
import { loginMethods, WebAccountContext } from "./shared";

const { unlocked, invoke, resource } = vi.hoisted(() => ({
  unlocked: vi.fn(), invoke: vi.fn(), resource: vi.fn(),
}));
vi.mock("@/stores/securityStore", () => ({ useSecurityStore: unlocked }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("./shared", async (load) => ({ ...await load<typeof import("./shared")>(), useResource: resource }));

const account: WebUser = {
  id: "a", username: "alice", admin: false, must_change: false,
  used_bytes: 0, quota_mb: 0, totp: true, has_key: true, login_methods: ["password"],
};
const admin = { ...account, id: "b", admin: true, username: "boss" };

function render(node: ReactNode, user = account) {
  return renderToStaticMarkup(
    <WebAccountContext.Provider value={{ user, update: vi.fn() }}>{node}</WebAccountContext.Provider>,
  );
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("account login settings", () => {
  it("offers verified email and restricts management to administrators", () => {
    const profile = render(<AccountPanel />, { ...account, email: "alice@example.org" });
    expect(profile).toContain("已绑定 alice@example.org");
    expect(profile).toContain('type="email"');
    expect(profile).toContain("发送验证码");
    expect(profile).toContain("登录日志");
    expect(profile).not.toMatch(/用户管理|封禁策略|主密码/);
    const panel = render(<AccountPanel />, admin);
    expect(panel).toContain("用户管理");
    expect(panel).toContain("封禁策略");
  });

  it("accepts each single factor and each pair but requires enrollment", () => {
    const combinations: LoginMethod[][] = [
      ["password"], ["totp"], ["key"], ["password", "totp"], ["password", "key"], ["totp", "key"],
    ];
    for (const methods of combinations) {
      expect(validSelection(account, methods)).toBe(true);
      const html = render(<LoginMethods />, { ...account, login_methods: methods });
      expect(html.match(/checked=""/g)).toHaveLength(methods.length);
      expect(html).toContain("同时通过两项验证");
      expect(html).toContain("不能代替 PIN");
    }
    expect(validSelection(account, [])).toBe(false);
    expect(validSelection(account, ["password", "password"])).toBe(false);
    expect(validSelection(account, ["password", "key", "totp"])).toBe(false);
    expect(validSelection({ ...account, totp: false }, ["totp"])).toBe(false);
    expect(validSelection({ ...account, has_key: false }, ["password", "key"])).toBe(false);
    expect(loginMethods({ ...account, login_methods: undefined })).toEqual(["password", "totp"]);
  });

  it("does not offer to revoke the last login method", () => {
    expect(render(<Authenticator />, { ...account, login_methods: ["totp"] })).not.toContain("解绑 Authenticator");
    const key = render(<LoginKey />, { ...account, login_methods: ["key"] });
    expect(key).toContain("重新生成密钥");
    expect(key).not.toContain(">撤销密钥<");
    const pair = render(<><LoginKey /><Authenticator /></>, { ...account, login_methods: ["totp", "key"] });
    expect(pair).toContain(">撤销密钥<");
    expect(pair).toContain("解绑 Authenticator");
  });

  it("saves the same plain text key via the OS picker and browser", async () => {
    const key = "cnk1_" + "a".repeat(64);
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    await saveLoginKey(key);
    expect(invoke).toHaveBeenCalledWith("remote_save_file", { name: "cloudnotes-login.cnkey", bytesBase64: btoa(key) });
    vi.useFakeTimers();
    const link = { href: "", download: "", click: vi.fn() };
    vi.stubGlobal("window", { setTimeout });
    vi.stubGlobal("document", { createElement: () => link });
    const createURL = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:test");
    const revokeURL = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    await saveLoginKey(key);
    expect(link.click).toHaveBeenCalledOnce();
    expect(link.download).toBe("cloudnotes-login.cnkey");
    expect(await (createURL.mock.calls[0][0] as Blob).text()).toBe(key);
    vi.runAllTimers();
    expect(revokeURL).toHaveBeenCalledWith("blob:test");
  });
});

describe("security events and administrator controls", () => {
  it("only allows managing ordinary users and loads the actual server limits", () => {
    resource.mockReturnValueOnce({ data: [admin, account, { ...admin, id: "other" }] });
    expect(render(<Users />, admin).match(/>管理</g)).toHaveLength(1);
    resource.mockReturnValueOnce({ data: { password_limit: 8, totp_limit: 3, recovery_limit: 11, lock_minutes: 45 } });
    const policy = render(<SecurityPolicy />, admin);
    expect(policy).toMatch(/name="password_limit"[^>]*value="8"/);
    expect(policy).toMatch(/name="recovery_limit"[^>]*value="11"/);
    expect(policy).toMatch(/max="1440"[^>]*name="lock_minutes"[^>]*value="45"/);
    expect(policy).toContain('autoComplete="current-password"');
  });

  it("only displays unread alerts while unlocked and keeps the administrator view separate", () => {
    const client = new QueryClient();
    const query = ["account/security", account.id, webSessionGeneration()];
    const events = [{ id: "warning", at: 1790000000000, username: "alice", ip: "192.0.2.1", device: "Browser",
      event: "登录失败", alert: true, success: false }];
    const alert = <QueryClientProvider client={client}><SecurityAlert /></QueryClientProvider>;
    client.setQueryData(query, { events, unread: 1 });
    unlocked.mockReturnValue(false);
    expect(render(alert)).toBe("");
    unlocked.mockReturnValue(true);
    expect(render(alert)).toContain("1 条未读安全警告");
    const log = <QueryClientProvider client={client}><SecurityLog /></QueryClientProvider>;
    expect(render(log)).toContain("192.0.2.1");
    expect(render(log)).not.toContain("查看所有用户");
    expect(render(log, admin)).toContain("查看所有用户");
    expect(render(log, admin)).not.toContain("192.0.2.1");
    client.setQueryData(query, { events, unread: 0 });
    expect(render(alert)).toBe("");
    client.setQueryData(query, { logs: [], unread: 0 });
    expect(render(alert)).toBe("");
    client.clear();
  });
});
