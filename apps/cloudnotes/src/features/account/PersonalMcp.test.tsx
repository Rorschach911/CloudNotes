import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mcpEndpoint, PersonalMcp } from "./PersonalMcp";
import { durationFields, durationMinutes, MAX_TTL_MINUTES, scheduleExpiry } from "./mcpOptions";

const { unlocked, status } = vi.hoisted(() => ({ unlocked: vi.fn(), status: vi.fn() }));
vi.mock("@/stores/securityStore", () => ({ useSecurityStore: unlocked }));
vi.mock("@/stores/workspaceStore", () => ({
  useWorkspaceStore: (select: Function) => select({ workspaces: [{ id: "ws", name: "笔记", is_locked: false }] }),
}));
vi.mock("@/lib/connection", () => ({ remoteAddress: () => "https://notes.example.org" }));
vi.mock("./shared", () => ({
  hint: "", row: "", section: "",
  useAction: () => ({ busy: false }), useResource: () => ({ data: status() }),
}));

describe("personal MCP access", () => {
  beforeEach(() => {
    unlocked.mockReturnValue(true);
    status.mockReturnValue({ active: false, max_ttl_minutes: MAX_TTL_MINUTES });
  });
  afterEach(() => vi.useRealTimers());
  it("shows existing permissions and allows revocation but no issuance while locked", () => {
    unlocked.mockReturnValue(false);
    status.mockReturnValue({ active: true, max_ttl_minutes: MAX_TTL_MINUTES, permissions: ["write", "export"] });
    const html = renderToStaticMarkup(<PersonalMcp />);
    expect(html).toContain("请先解锁保险库");
    expect(html).toContain("撤销访问");
    expect(html).toContain("写入、导出");
    expect(html).not.toContain("生成令牌");
    expect(html).not.toContain("重新生成");
  });
  it("keeps the legacy read-only grant revocable but blocks permission edits", () => {
    status.mockReturnValue({ active: true, workspace_id: "ws" });
    const html = renderToStaticMarkup(<PersonalMcp />);
    expect(html).toContain("请升级");
    expect(html).toContain("撤销访问");
    expect(html).not.toContain("授权工作区");
  });
  it("defaults to 30 minutes with read only and no preselected workspace", () => {
    const html = renderToStaticMarkup(<PersonalMcp />);
    expect(html).toContain('value="30" selected=""');
    expect(html).toContain('value="" selected=""');
    expect(html.match(/checked=""/g)).toHaveLength(1);
    expect(html).toMatch(/checked=""\s*\/><span[^>]*>读取/);
    expect(html).toContain("重启服务器后授权仍然有效");
  });
  it("restores an export-only custom grant without adding a read permission", () => {
    status.mockReturnValue({ active: true, max_ttl_minutes: MAX_TTL_MINUTES, workspace_id: "ws",
      permissions: ["export"], ttl_minutes: 180, expires_at: Date.now() + 180 * 60_000 });
    const html = renderToStaticMarkup(<PersonalMcp />);
    expect(html).toContain('value="ws" selected=""');
    expect(html).toContain('value="custom" selected=""');
    expect(html).toContain('value="hours" selected=""');
    expect(html).toContain('value="3"');
    expect(html.match(/checked=""/g)).toHaveLength(1);
    expect(html).toMatch(/checked=""\s*\/><span[^>]*>导出/);
    expect(html).toContain("旧令牌立即失效");
  });
  it("checks custom duration limits in all units", () => {
    for (const [unit, maximum] of [["days", 365], ["hours", 8760], ["minutes", 525600]] as const) {
      expect(durationMinutes(String(maximum), unit)).toBe(MAX_TTL_MINUTES);
      expect(durationMinutes(String(maximum + 1), unit)).toBeNull();
      for (const bad of ["", "0", "-1", "1.5", "1e3"]) expect(durationMinutes(bad, unit)).toBeNull();
    }
    expect(durationMinutes("1", "minutes")).toBe(1);
    expect(durationFields(180)).toEqual({ preset: "custom", unit: "hours", value: "3" });
    expect(durationFields(2880)).toEqual({ preset: "custom", unit: "days", value: "2" });
  });
  it("expires one-year grants exactly once without overflowing browser timers", () => {
    vi.useFakeTimers();
    const done = vi.fn();
    const year = MAX_TTL_MINUTES * 60_000;
    const cancel = scheduleExpiry(Date.now() + year, done);
    vi.advanceTimersByTime(year - 1);
    expect(done).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(done).toHaveBeenCalledOnce();
    cancel();
    const abort = scheduleExpiry(Date.now() + year, done);
    abort();
    vi.advanceTimersByTime(year);
    expect(done).toHaveBeenCalledOnce();
  });
  it.each([
    "https://notes.example.org", "http://localhost:8080", "http://127.0.0.1",
    "http://192.168.1.2:18080", "http://10.0.0.1", "http://172.31.255.255",
    "http://100.64.0.1", "http://[fd44::1]", "http://[::1]",
  ])("builds the MCP URL on the same server for %s", (origin) => {
    expect(mcpEndpoint(origin)).toBe(origin + "/mcp");
  });
  it.each([
    "http://notes.example.org", "http://192.168.1.2.example.org", "http://172.32.0.1",
    "http://100.128.0.1", "http://[2001:db8::1]", "https://user@example.org",
    "https://example.org/path", "tauri://localhost",
  ])("blocks cleartext public or malformed addresses for %s", (origin) => {
    expect(mcpEndpoint(origin)).toBeNull();
  });
});
