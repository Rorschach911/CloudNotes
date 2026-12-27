import { Button, Input } from "@cloudnotes/ui";
import { QRCodeSVG } from "qrcode.react";
import { useState } from "react";
import { webPost, type WebUser } from "@/lib/web";
import { keyExpired } from "./keyExpiry";
import {
  CurrentPassword, getNewPassword, hint, loginMethods, NewPassword, onlyLoginMethod, section, Username, useWebAccount, useAction,
} from "./shared";

export function ChangePassword() {
  const { user, update } = useWebAccount();
  const { busy, notice, run } = useAction();

  return (
    <form className={section} onSubmit={(event) => {
      event.preventDefault();
      const form = event.currentTarget;
      const data = new FormData(form);
      void run(async () => {
        const new_password = getNewPassword(data);
        const password = data.get("password");
        if (new_password !== data.get("confirm")) throw new Error("两次输入的新登录密码不一致。");
        if (new_password === password) throw new Error("请使用与当前密码不同的新登录密码。");
        update(await webPost<WebUser>("account/password", { password, new_password }));
        form.reset();
      }, "登录密码已修改。");
    }}>
      <h3 className="m-0 text-sm font-semibold">修改登录密码</h3>
      {user.must_change && <p className={hint}>首次登录或密码重置后，请先修改登录密码。</p>}
      <input type="hidden" name="username" value={user.username} autoComplete="username" />
      <CurrentPassword />
      <NewPassword />
      <Input label="确认新登录密码" type="password" name="confirm" autoComplete="new-password" required />
      {notice}
      <Button type="submit" variant="primary" loading={busy}>保存新密码</Button>
    </form>
  );
}

export function PersonalAccount() {
  const { user, update } = useWebAccount();
  const { busy, notice, run } = useAction();
  return (
    <>
      <EmailBinding />
      <form className={section} onSubmit={(event) => {
        event.preventDefault();
        const form = event.currentTarget;
        const data = new FormData(form);
        void run(async () => {
          update(await webPost<WebUser>("account/rename", {
            username: String(data.get("username")).trim(), password: data.get("password"),
          }));
          form.reset();
        }, "用户名已修改，请使用新用户名登录。");
      }}>
        <h3 className="m-0 text-sm font-semibold">修改用户名</h3>
        <Username key={user.username} current={user.username} />
        <CurrentPassword />
        {notice}
        <Button type="submit" variant="primary" loading={busy}>保存用户名</Button>
      </form>
      <ChangePassword />
    </>
  );
}

function EmailBinding() {
  const { user, update } = useWebAccount();
  const { busy, notice, run, clearNotice } = useAction();
  const [pending, setPending] = useState("");
  return (
    <form className={section} key={pending || "start"} onSubmit={(event) => {
      event.preventDefault();
      const form = event.currentTarget;
      const data = new FormData(form);
      void run(async () => {
        if (pending) {
          update(await webPost<WebUser>("account/email/confirm", { email: pending, code: data.get("code") }));
          setPending("");
        } else {
          const email = String(data.get("email")).trim();
          await webPost("account/email/start", { email, password: data.get("password") });
          setPending(email);
        }
        form.reset();
      }, pending ? "邮箱已验证，可以使用该邮箱登录。" : "");
    }}>
      <h3 className="m-0 text-sm font-semibold">绑定邮箱</h3>
      <p className={hint + " break-all"}>{user.email
        ? "已绑定 " + user.email + "。更换后，原邮箱将无法用于登录或找回密码。"
        : "验证后可用邮箱代替用户名登录。找回密码时，系统会将重置后的密码发送到此邮箱。"}</p>
      {pending ? (
        <>
          <p role="status" className="break-all text-sm">验证码已发送至 {pending}。</p>
          <Input label="6 位邮箱验证码" name="code" autoComplete="one-time-code" inputMode="numeric"
            pattern="[0-9]{6}" maxLength={6} required />
        </>
      ) : (
        <>
          <Input label={user.email ? "新邮箱" : "邮箱"} type="email" name="email" autoComplete="email"
            autoCapitalize="none" spellCheck={false} required />
          <CurrentPassword />
        </>
      )}
      {notice}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" variant="primary" loading={busy}>{pending ? "验证并绑定邮箱" : "发送验证码"}</Button>
        {pending && <Button disabled={busy} onClick={() => {
          clearNotice();
          setPending("");
        }}>返回修改或重发</Button>}
      </div>
    </form>
  );
}

interface Enrollment { secret: string; uri: string }

export function Authenticator() {
  const { user, update } = useWebAccount();
  const { busy, notice, run, clearNotice } = useAction();
  const [setup, setSetup] = useState<Enrollment>();
  const [codes, setCodes] = useState<string[]>();

  if (codes) return (
    <section className={section}>
      <h3 className="m-0 text-sm font-semibold">已绑定 Authenticator，请保存恢复码</h3>
      <p className={hint}>恢复码仅显示一次，请离线保存。使用密码和验证器组合登录时，可先选择密码登录，再用一个恢复码完成二次验证。每个恢复码仅可使用一次。</p>
      <pre className="select-text whitespace-pre-wrap break-all rounded-lg bg-[var(--cn-bg-surface)] p-3 text-sm">{codes.join("\n")}</pre>
      <Button variant="primary" onClick={() => setCodes(undefined)}>我已保存恢复码</Button>
    </section>
  );

  const active = loginMethods(user);
  const onlyActive = onlyLoginMethod(user, "totp") ||
    (keyExpired(user) && active.includes("key") && active.includes("totp"));
  if (onlyActive) return (
    <section className={section}>
      <h3 className="m-0 text-sm font-semibold">Authenticator · 已绑定</h3>
      <p className={hint}>这是当前唯一有效的登录凭据。请先保存其他有效的登录方式，再解绑验证器。</p>
    </section>
  );

  return (
    <form className={section} key={setup ? "verify" : user.totp ? "disable" : "start"}
      onSubmit={(event) => {
        event.preventDefault();
        const form = event.currentTarget;
        const data = new FormData(form);
        const password = data.get("password");
        const code = String(data.get("code") ?? "").trim();
        void run(async () => {
          if (setup) {
            const { recovery_codes, ...account } =
              await webPost<Partial<WebUser> & { recovery_codes: string[] }>("account/totp/confirm", { code });
            setCodes(recovery_codes);
            setSetup(undefined);
            update({ totp: true, ...account });
          } else if (user.totp) {
            const account = await webPost<Partial<WebUser>>("account/totp/disable", { password, code });
            update({ totp: false, ...account });
          } else {
            setSetup(await webPost<Enrollment>("account/totp/start", { password }));
          }
          form.reset();
        }, user.totp ? "已解绑 Authenticator。" : "");
      }}>
      <h3 className="m-0 text-sm font-semibold">Authenticator · {user.totp ? "已绑定" : "未绑定"}</h3>
      {setup ? (
        <>
          <p className={hint}>在验证器中扫描下方二维码，或手动输入密钥。选择基于时间的验证码，再输入应用中显示的 6 位数字。</p>
          <div className="flex flex-wrap items-center gap-4">
            <QRCodeSVG size={176} value={setup.uri} marginSize={4} title="Authenticator 绑定二维码" />
            <code className="min-w-36 flex-1 select-text break-all text-sm">{setup.secret}</code>
          </div>
          <Input label="6 位动态验证码" inputMode="numeric" name="code" autoComplete="one-time-code"
            pattern="[0-9]{6}" maxLength={6} required />
        </>
      ) : (
        <>
          <p className={hint}>{user.totp
            ? loginMethods(user).includes("totp")
              ? "解绑后，登录将不再要求动态验证码，原有恢复码也会失效。"
              : "当前登录无需验证器。解绑后，原有恢复码会失效。"
            : onlyLoginMethod(user, "password")
              ? "绑定后，登录时将同时要求登录密码和动态验证码。可在上方修改登录方式。"
              : "绑定后，可在上方选择使用验证器生成的动态验证码登录。"}</p>
          <CurrentPassword />
          {user.totp && <Input label="动态验证码或恢复码" name="code" autoComplete="one-time-code" required />}
        </>
      )}
      {notice}
      <div className="flex gap-2">
        <Button type="submit" variant={user.totp ? "danger" : "primary"} loading={busy}>
          {setup ? "验证并绑定" : user.totp ? "解绑 Authenticator" : "绑定 Authenticator"}
        </Button>
        {setup && <Button disabled={busy} onClick={() => {
          clearNotice();
          setSetup(undefined);
        }}>取消</Button>}
      </div>
    </form>
  );
}
