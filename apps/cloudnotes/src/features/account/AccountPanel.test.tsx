import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { webSessionGeneration, type LoginMethod, type WebUser } from "@/lib/web";
import { AccountPanel } from "./AccountPanel";
import { Users } from "./Administration";
import { HistorySettings } from "./HistorySettings";
import { LoginKey, saveLoginKey } from "./LoginKey";
import { LoginMethods, validSelection } from "./LoginMethods";
import { keyDeadline, keyDurations, localDeadline } from "./keyExpiry";
import { Authenticator } from "./PersonalAccount";
import { filterSecurityLog, SecurityAlert, SecurityLog } from "./SecurityAlert";
import { SecurityPolicy } from "./SecurityPolicy";
import { SmtpSettings, smtpPayload, type SmtpConfig } from "./SmtpSettings";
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
    expect(profile).not.toMatch(/用户管理|封禁策略|邮件服务|主密码/);
    const panel = render(<AccountPanel />, admin);
    expect(panel).toContain("用户管理");
    expect(panel).toContain("版本留存");
    expect(profile).not.toContain("版本留存");
    expect(panel).toContain("封禁策略");
    expect(panel).toContain("邮件服务");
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
      expect(html).toContain("手动锁定或超时后用 PIN 解锁");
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

  it("accepts permanent, relative and local deadlines, rejecting past and invalid dates", () => {
    const now = new Date(2031, 4, 12, 10, 30).getTime();
    expect(keyDeadline("never", "", now)).toBeNull();
    for (const minutes of keyDurations.keys()) {
      expect(keyDeadline(String(minutes), "", now)).toBe(now + minutes * 60_000);
    }
    expect(keyDeadline("custom", "2031-05-12T10:31", now)).toBe(now + 60_000);
    for (const invalid of ["", "invalid", localDeadline(now), localDeadline(now - 60_000), "2032-02-31T12:30"]) {
      expect(() => keyDeadline("custom", invalid, now)).toThrow();
    }
    expect(() => keyDeadline("0", "", now)).toThrow();
  });

  it("shows the active deadline and permits replacing or deselecting an expired key without extending it", () => {
    vi.useFakeTimers();
    const now = new Date(2031, 4, 12, 10, 30).getTime();
    vi.setSystemTime(now);
    const user: WebUser = { ...account, login_methods: ["key"], key_expires_at: now + 60_000 };
    const generate = render(<LoginKey />, { ...account, has_key: false });
    expect(generate).toContain("自定义到期时间");
    expect(generate).toContain("永久有效");
    expect(render(<LoginKey />, account)).toContain("当前密钥永久有效");
    const current = render(<LoginKey />, user);
    expect(current).toContain("2031-05-12 10:31");
    expect(current).toContain("修改有效期");
    expect(current).toContain("唯一的登录方式");
    expect(validSelection(user, ["key"])).toBe(true);
    vi.advanceTimersByTime(60_000);
    const expired = render(<LoginKey />, user);
    expect(expired).toContain("已过期");
    expect(expired).toContain("重新生成密钥");
    expect(expired).not.toContain("修改有效期");
    expect(validSelection(user, ["key", "totp"])).toBe(false);
    expect(validSelection(user, ["totp"])).toBe(true);
    expect(render(<LoginMethods />, user)).toMatch(/<input (?![^>]*disabled)[^>]*checked=""[^>]*value="key"/);
    expect(render(<Authenticator />, { ...user, login_methods: ["totp", "key"] })).not.toContain("解绑 Authenticator");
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

describe("administrator SMTP settings", () => {
  const settings: SmtpConfig = {
    source: "saved", host: "smtp.example.org", port: 587, tls: "starttls",
    from: "notes@example.org", username: "sender", has_password: true,
  };

  function form(fields: Record<string, string> = {}) {
    const data = new FormData();
    const values = {
      host: settings.host, port: String(settings.port), tls: settings.tls, from: settings.from,
      smtp_username: settings.username, smtp_password: "", password: "confirm", ...fields,
    };
    for (const [key, value] of Object.entries(values)) data.set(key, value);
    return data;
  }

  it("restricts setup to admins and distinguishes saved, environment and unconfigured servers", () => {
    expect(render(<SmtpSettings />)).toBe("");
    resource.mockReturnValueOnce({ data: settings });
    const saved = render(<SmtpSettings />, admin);
    expect(resource).toHaveBeenLastCalledWith("admin/smtp");
    expect(saved).toContain("使用已保存配置");
    expect(saved).toContain("确认恢复环境配置");
    expect(saved).toContain("发送测试邮件");
    expect(saved.indexOf("邮件发送测试")).toBeLessThan(saved.indexOf("SMTP 主机"));
    expect(saved).toContain("smtp.example.org:587");
    expect(saved).toContain("超级管理员登录密码");
    expect(saved).toContain("留空保留原密码");
    expect(saved).toContain("主机、端口、TLS 模式或用户名");
    expect(saved).not.toMatch(/name="smtp_password"[^>]*value=/);
    resource.mockReturnValueOnce({ data: { ...settings, source: "env" } });
    const env = render(<SmtpSettings />, admin);
    expect(env).toContain("使用环境配置");
    expect(env).not.toContain("恢复环境配置");
    resource.mockReturnValueOnce({ data: { ...settings, source: "none", has_password: false } });
    const empty = render(<SmtpSettings />, admin);
    expect(empty).toContain("保存邮件设置");
    expect(empty).toContain("请先在下方保存 SMTP 配置");
    expect(empty).toMatch(/<button[^>]*disabled=""[^>]*>[^<]*发送测试邮件/);
  });

  it("keeps a password only for the same server and user, or explicitly replaces or clears it", () => {
    const keep = smtpPayload(settings, form());
    expect(keep).not.toHaveProperty("smtp_password");
    expect(keep).toMatchObject({ password: "confirm", port: 587 });
    expect(smtpPayload(settings, form({ host: " SMTP.Example.org ", from: "other@example.org" })))
      .not.toHaveProperty("smtp_password");
    expect(() => smtpPayload(settings, form({ smtp_username: "" }))).toThrow();
    expect(() => smtpPayload({ ...settings, has_password: false }, form())).toThrow();
    expect(smtpPayload(settings, form({ smtp_password: " new secret ", smtp_username: "other" })))
      .toMatchObject({ password: "confirm", smtp_password: " new secret ", username: "other" });
    expect(smtpPayload(settings, form({ clear_password: "on", smtp_password: "ignored" })))
      .toMatchObject({ smtp_password: "", username: "" });
    expect(smtpPayload({ ...settings, has_password: false }, form({ smtp_username: "" })))
      .not.toHaveProperty("smtp_password");
    for (const port of ["0", "65536", "25.8"]) expect(() => smtpPayload(settings, form({ port }))).toThrow();
    expect(() => smtpPayload(settings, form({ tls: "plain" }))).toThrow();
  });

  it.each([
    ["host", "other.example.org"], ["port", "2525"], ["tls", "tls"], ["smtp_username", "other"],
  ])("requires a fresh SMTP credential when %s changes", (field, value) => {
    const changed = { [field]: value };
    expect(() => smtpPayload(settings, form(changed))).toThrow("SMTP 密码");
    expect(smtpPayload(settings, form({ ...changed, smtp_password: "replacement" })))
      .toMatchObject({ smtp_password: "replacement" });
    expect(smtpPayload(settings, form({ ...changed, clear_password: "on" })))
      .toMatchObject({ username: "", smtp_password: "" });
  });

  it("does not include an unsaved server or SMTP password when testing or resetting", () => {
    const draft = form({ host: "uncommitted.example.org", smtp_password: "new secret", to: " test@example.org " });
    expect(smtpPayload(settings, draft, "test")).toEqual({ password: "confirm", to: "test@example.org" });
    expect(smtpPayload(settings, draft, "reset")).toEqual({ password: "confirm", reset: true });
  });
});

describe("security events and administrator controls", () => {
  it("discloses the version limit, scope and permanent pruning before saving", () => {
    resource.mockReturnValueOnce({ data: { limit: null } });
    expect(render(<HistorySettings />, admin)).toContain("尚未设置统一上限");
    resource.mockReturnValueOnce({ data: { limit: 25 } });
    const html = render(<HistorySettings />, admin);
    expect(html).toMatch(/min="1"[^>]*max="1000"[^>]*name="limit"[^>]*value="25"/);
    expect(html).toContain("永久删除");
    expect(html).toContain('autoComplete="current-password"');
  });

  it("filters login outcomes independently of security changes and warnings", () => {
    const success = { id: "a", at: 1790000000000, username: "Alice", ip: "192.0.2.1",
      device: "Browser", event: "密码登录", alert: false, success: true, login: true };
    const failure = { ...success, id: "b", success: false, alert: true, event: "验证失败" };
    const change = { ...success, id: "c", login: false, event: "修改了登录密码" };
    const records = [success, failure, change];
    expect(filterSecurityLog(records, " ALIce ", "login", false)).toEqual([success, failure]);
    expect(filterSecurityLog(records, "browser", "successful", false)).toEqual([success]);
    expect(filterSecurityLog(records, "192.0.2", "failed", true)).toEqual([failure]);
    expect(filterSecurityLog(records, "修改", "all", false)).toEqual([change]);
  });

  it("only allows managing ordinary users and loads the actual server limits", () => {
    resource.mockReturnValueOnce({ data: [admin, account, { ...admin, id: "other" }] });
    expect(render(<Users />, admin).match(/>管理</g)).toHaveLength(1);
    resource.mockReturnValueOnce({ data: { password_limit: 8, totp_limit: 3, recovery_limit: 11, lock_minutes: 45, password_retry_seconds: 17 } });
    const policy = render(<SecurityPolicy />, admin);
    expect(policy).toMatch(/name="password_limit"[^>]*value="8"/);
    expect(policy).toMatch(/name="recovery_limit"[^>]*value="11"/);
    expect(policy).toMatch(/max="1440"[^>]*name="lock_minutes"[^>]*value="45"/);
    expect(policy).toMatch(/min="0"[^>]*max="3600"[^>]*name="password_retry_seconds"[^>]*value="17"/);
    expect(policy).toContain('autoComplete="current-password"');
  });

  it("distinguishes a disabled password wait from a server without the setting", () => {
    const limits = { password_limit: 8, totp_limit: 3, recovery_limit: 11, lock_minutes: 45 };
    resource.mockReturnValueOnce({ data: { ...limits, password_retry_seconds: 0 } });
    expect(render(<SecurityPolicy />, admin)).toMatch(/name="password_retry_seconds"[^>]*value="0"/);
    resource.mockReturnValueOnce({ data: limits });
    const legacy = render(<SecurityPolicy />, admin);
    expect(legacy).not.toContain('name="password_retry_seconds"');
    expect(legacy).toContain("升级服务器");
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
