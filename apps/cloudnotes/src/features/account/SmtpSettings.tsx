import { Badge, Button, Input } from "@cloudnotes/ui";
import { useState, type FormEvent } from "react";
import { webPost } from "@/lib/web";
import { hint, row, section, useAction, useResource, useWebAccount } from "./shared";

export interface SmtpConfig {
  source: "env" | "saved" | "none";
  host: string;
  port: number;
  tls: "starttls" | "tls";
  from: string;
  username: string;
  has_password: boolean;
}

const sources = { env: "使用环境配置", saved: "使用已保存配置", none: "未配置" };
const ports = { starttls: 587, tls: 465 };
const messages = {
  save: "邮件服务已保存。可发送测试邮件检查投递。",
  test: "邮件服务器已接受测试邮件，请检查收件箱和垃圾邮件。",
  reset: "已清除自定义设置，恢复使用环境配置。",
};
type Action = keyof typeof messages;

function canKeepPassword(current: SmtpConfig, login: Pick<SmtpConfig, "host" | "port" | "tls" | "username">) {
  return current.has_password && current.host === login.host.trim().toLowerCase()
    && current.port === login.port && current.tls === login.tls && current.username === login.username;
}

export function smtpPayload(current: SmtpConfig, form: FormData, action: Action = "save") {
  const password = form.get("password");
  if (action === "reset") return { password, reset: true };
  if (action === "test") return { password, to: String(form.get("to") ?? "").trim() };
  const host = String(form.get("host") ?? "").trim().toLowerCase();
  const port = Number(form.get("port"));
  const tls = form.get("tls");
  const from = String(form.get("from") ?? "").trim();
  const clear = form.has("clear_password");
  const username = clear ? "" : String(form.get("smtp_username") ?? "");
  const secret = String(form.get("smtp_password") ?? "");
  if (!host || !from || (tls !== "starttls" && tls !== "tls")
      || !Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error("请检查 SMTP 主机、端口、加密方式和发件邮箱。");
  }
  if (!clear && !username && (secret || current.has_password)) {
    throw new Error("请填写 SMTP 用户名，或清除原凭据并使用免认证中继。");
  }
  if (username && !secret && !canKeepPassword(current, { host, port, tls, username })) {
    throw new Error("首次配置或更换主机、端口、TLS 模式或用户名后，请填写 SMTP 密码或授权码。");
  }
  return {
    host, port, tls, from, username, password,
    // Omitting this field retains the existing secret. An empty value removes it.
    ...(clear ? { smtp_password: "" } : secret ? { smtp_password: secret } : {}),
  };
}

function SmtpFields({ current }: { current: SmtpConfig }) {
  const [host, setHost] = useState(current.host);
  const [username, setUsername] = useState(current.username);
  const [tls, setTls] = useState(current.tls);
  const [port, setPort] = useState(String(current.port || ports[tls]));
  const [clear, setClear] = useState(false);
  const keep = canKeepPassword(current, { host, port: Number(port), tls, username });
  return (
    <>
      <Input label="SMTP 主机" name="host" value={host} onChange={(e) => setHost(e.target.value)} required autoCapitalize="none"
        placeholder="smtp.example.com" spellCheck={false} />
      <div className="grid min-w-0 grid-cols-1 gap-3 sm:grid-cols-2">
        <label className="flex min-w-0 flex-col gap-1 text-sm">
          加密方式
          <select name="tls" value={tls}
            className="h-10 w-full min-w-0 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2"
            onChange={(event) => {
              const next = event.target.value as SmtpConfig["tls"];
              if (!port || Number(port) === ports[tls]) setPort(String(ports[next]));
              setTls(next);
            }}>
            <option value="starttls">STARTTLS</option>
            <option value="tls">隐式 TLS</option>
          </select>
        </label>
        <Input type="number" inputMode="numeric" name="port" min={1} max={65535} step={1} required
          label="端口" value={port} onChange={(e) => setPort(e.target.value)} hint={"常用端口为 " + ports[tls]} />
      </div>
      <Input label="发件邮箱" type="email" name="from" defaultValue={current.from} autoComplete="off"
        autoCapitalize="none" spellCheck={false} required placeholder="cloudnotes@example.com" />
      {current.has_password && (
        <label className="flex items-center gap-2 text-sm">
          <input type="checkbox" name="clear_password" checked={clear} onChange={(e) => setClear(e.target.checked)} />
          清除 SMTP 用户名和密码，使用免认证中继
        </label>
      )}
      {!clear && (
        <>
          <Input label="SMTP 用户名" name="smtp_username" value={username} onChange={(e) => setUsername(e.target.value)}
            autoComplete="off" autoCapitalize="none" spellCheck={false} />
          <Input label="SMTP 密码或授权码" type="password" name="smtp_password" autoComplete="new-password"
            required={!!username && !keep}
            hint={keep ? "留空保留原密码。更换主机、端口、TLS 模式或用户名时请重新填写。"
              : current.has_password ? "连接或账号信息已更改，请重新填写 SMTP 密码或授权码。"
              : "使用免认证中继时，SMTP 用户名和密码可同时留空。"} />
        </>
      )}
    </>
  );
}

function AdminPassword() {
  const { user } = useWebAccount();
  return (
    <>
      <input type="hidden" name="username" value={user.username} autoComplete="username" />
      <Input label="超级管理员登录密码" name="password" type="password" autoComplete="current-password" required />
    </>
  );
}

export function SmtpSettings() {
  const { user } = useWebAccount();
  return user.admin ? <SmtpPanel /> : null;
}

function SmtpPanel() {
  const { user } = useWebAccount();
  const config = useResource<SmtpConfig>("admin/smtp");
  const { busy, notice, run, clearNotice } = useAction();
  const [action, setAction] = useState<Action>();
  const [revision, setRevision] = useState(0);
  const current = config.data;
  const blocked = busy || config.loading;
  const submit = (next: Action) => (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!current || blocked) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    setAction(next);
    void run(async () => {
      const request = smtpPayload(current, data, next);
      if (next === "test") {
        await webPost("admin/smtp/test", request);
        form.reset();
      } else {
        config.setData(await webPost<SmtpConfig>("admin/smtp", request));
        // Remount secret inputs even if the public settings did not change.
        setRevision((value) => value + 1);
      }
    }, messages[next]);
  };
  return (
    <>
      <section className={section}>
        <div className={row}>
          <h3 className="m-0 text-sm font-semibold">邮件服务 · SMTP</h3>
          <Button size="sm" disabled={blocked} onClick={() => {
            clearNotice();
            void config.refresh();
          }}>刷新</Button>
        </div>
        <p className={hint}>用于发送邮箱验证码和临时密码。保存后，服务器优先使用此处的配置。</p>
        {config.notice}
        {current && !config.loading && (
          <div className="space-y-3" key={revision}>
            <Badge variant={current.source === "none" ? "warning" : "success"}>{sources[current.source]}</Badge>
            <form aria-label="邮件发送测试" className="space-y-3 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-3"
              onSubmit={submit("test")}>
              <h4 className="m-0 text-sm font-semibold">邮件发送测试</h4>
              {current.source === "none" ? (
                <p className={hint}>请先在下方保存 SMTP 配置，再发送测试邮件。</p>
              ) : (
                <>
                  <p className={hint + " break-all"}>使用已生效的 {current.host}:{current.port} 和发件邮箱 {current.from}。如有改动，请先保存。</p>
                  <fieldset className="m-0 min-w-0 space-y-3 border-0 p-0" disabled={busy}>
                    <Input label="收件邮箱" name="to" type="email" defaultValue={user.email ?? ""} autoComplete="off" required />
                    <AdminPassword />
                  </fieldset>
                </>
              )}
              <Button type="submit" disabled={blocked || current.source === "none"} loading={busy && action === "test"}>发送测试邮件</Button>
              {action === "test" && notice}
            </form>
            <form aria-label="保存邮件设置" className="space-y-3" onSubmit={submit("save")}>
              <h4 className="m-0 text-sm font-semibold">发件设置</h4>
              <fieldset className="m-0 min-w-0 space-y-3 border-0 p-0" disabled={busy}>
                <SmtpFields current={current} />
                <AdminPassword />
              </fieldset>
              <Button variant="primary" type="submit" loading={busy && action === "save"} disabled={busy}>保存邮件设置</Button>
            </form>
            {action === "save" && notice}
            {current.source === "saved" && (
              <details>
                <summary className="cursor-pointer text-sm text-[var(--cn-danger)]">恢复环境配置</summary>
                <form aria-label="恢复环境配置" className="mt-3 space-y-3" onSubmit={submit("reset")}>
                  <p className={hint}>将删除自定义 SMTP 设置和凭据。如果服务器未配置环境变量，邮箱绑定和密码找回将暂停。</p>
                  <AdminPassword />
                  <Button type="submit" variant="danger" disabled={busy} loading={busy && action === "reset"}>确认恢复环境配置</Button>
                </form>
              </details>
            )}
            {action === "reset" && notice}
          </div>
        )}
      </section>
    </>
  );
}
