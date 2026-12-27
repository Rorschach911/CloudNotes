import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LoginForm } from "./ServerLogin";

describe("server login", () => {
  afterEach(() => vi.unstubAllGlobals());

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
});
