import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { ConnectionChooser } from "./ConnectionChooser";

function render(address = "", error = "") {
  const actions = { onLocal: vi.fn(), onTest: vi.fn(), onConnect: vi.fn(), onRemove: vi.fn() };
  const html = renderToStaticMarkup(
    <ConnectionChooser initialAddress={address} initialError={error}
      servers={["https://notes.example.org", "http://192.168.1.5:18080"]} {...actions} />,
  );
  for (const action of Object.values(actions)) expect(action).not.toHaveBeenCalled();
  return html;
}

describe("native connection chooser", () => {
  it("keeps local mode available without a network probe or automatic sign-in", () => {
    const html = render("https://notes.example.org");
    expect(html).toContain("本地使用");
    expect(html).toContain("连接服务器");
    expect(html).toContain("下次自动进入所选模式");
    expect(html).not.toContain("checked=");
    expect(html).not.toContain("notes.example.org");
  });

  it("offers an editable address, saved servers and a way back after automatic connection fails", () => {
    const html = render("http://192.168.1.5:18080", "连接超时");
    expect(html).toContain('value="http://192.168.1.5:18080"');
    expect(html).toContain("连接超时");
    expect(html).toContain("返回选择使用方式");
    expect(html).toContain("测试连接");
    expect(html).toContain("移除地址 https://notes.example.org");
    expect(html).toContain("明文传输");
    expect(html).not.toContain('type="password"');
  });

  it("does not show a cleartext warning for HTTPS or expose HTML from an error", () => {
    const html = render("https://notes.example.org", "<b>未连接</b>");
    expect(html).not.toContain("明文传输");
    expect(html).toContain("&lt;b&gt;未连接&lt;/b&gt;");
  });
});
