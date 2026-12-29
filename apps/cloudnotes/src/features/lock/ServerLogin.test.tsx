import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LoginForm } from "./ServerLogin";

describe("server login", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("resumes a password wait after navigation and ignores stale or invalid deadlines", () => {
    vi.useFakeTimers();
    const now = Date.now();
    vi.stubGlobal("window", { isSecureContext: true });
    const getItem = vi.fn().mockReturnValue(String(now + 4500));
    vi.stubGlobal("sessionStorage", { getItem });
    const render = () => renderToStaticMarkup(<LoginForm onLogin={vi.fn()} initialError="" />);
    expect(render()).toContain("5 秒后可再次提交密码");
    expect(getItem).toHaveBeenCalledWith("cloudnotes.passwordRetry:web");
    vi.setSystemTime(now + 4000);
    expect(render()).toContain("1 秒后可再次提交密码");
    vi.setSystemTime(now + 4500);
    expect(render()).not.toContain("再次提交密码");
    getItem.mockReturnValue(String(now + 4_000_000));
    expect(render()).not.toContain("再次提交密码");
    getItem.mockImplementation(() => { throw new Error("Storage is disabled"); });
    expect(render()).toContain("登录密码");
  });

  it("offers three individual methods and keeps recovery separate from the first password step", () => {
    vi.stubGlobal("window", { isSecureContext: true });
    const html = renderToStaticMarkup(<LoginForm onLogin={vi.fn()} initialError="" />);
    expect(html).toContain('role="radiogroup" aria-label="登录方式"');
    const choices = html.match(/<input[^>]*type="radio"[^>]*>/g) ?? [];
    expect(choices).toHaveLength(3);
    expect(choices[0]).toContain('value="password"');
    expect(choices[0]).toContain('checked=""');
    expect(choices[1]).toContain('value="totp"');
    expect(choices[2]).toContain('value="key"');
    expect(html).toContain("用户名或已绑定邮箱");
    expect(html).toContain("加法验证码");
    expect(html).toContain("找回密码");
    expect(html).toContain("恢复词登录");
    expect(html).not.toMatch(/<select|组合验证|恢复码|name="code"|name="key"/);
  });

  it("prefills the last verified account or offers the stored key without rendering a credential", () => {
    const saved = { id: "a", username: "alice", identifier: "alice@example.org", method: "password", hasKey: true };
    vi.stubGlobal("window", { isSecureContext: true, localStorage: { getItem: () => JSON.stringify(saved) } });
    const render = () => renderToStaticMarkup(<LoginForm onLogin={vi.fn()} initialError="" />);
    expect(render()).toContain('value="alice@example.org"');
    saved.method = "key";
    const html = render();
    expect(html).toContain("已加载 <bdi>alice</bdi> 的登录密钥");
    expect(html).toContain("更换密钥");
    expect(html).toContain("忘记本机密钥");
    expect(html).not.toContain('name="key"');
    expect(html).not.toContain('type="file"');
  });
});
