import { Button, Input } from "@cloudnotes/ui";
import { QRCodeSVG } from "qrcode.react";
import { useState } from "react";
import { webPost, type WebUser } from "@/lib/web";
import {
  CurrentPassword, getNewPassword, hint, NewPassword, section, Username, useWebAccount, useAction,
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
      <p className={hint}>{user.must_change && "首次登录或密码重置后，请先修改登录密码。"}保险库主密码保持不变。</p>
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

interface Enrollment { secret: string; uri: string }

export function Authenticator() {
  const { user, update } = useWebAccount();
  const { busy, notice, run } = useAction();
  const [setup, setSetup] = useState<Enrollment>();
  const [codes, setCodes] = useState<string[]>();

  if (codes) return (
    <section className={section}>
      <h3 className="m-0 text-sm font-semibold">已开启二次认证，请保存恢复码</h3>
      <p className={hint}>恢复码仅显示一次。请复制到安全的离线位置。无法使用验证器时，可在登录时输入任一未使用的恢复码。每个恢复码仅可使用一次。</p>
      <pre className="select-text whitespace-pre-wrap break-all rounded-lg bg-[var(--cn-bg-surface)] p-3 text-sm">{codes.join("\n")}</pre>
      <Button variant="primary" onClick={() => setCodes(undefined)}>我已保存恢复码</Button>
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
            const result = await webPost<{ recovery_codes: string[] }>("account/totp/confirm", { code });
            setCodes(result.recovery_codes);
            setSetup(undefined);
            update({ totp: true });
          } else if (user.totp) {
            await webPost("account/totp/disable", { password, code });
            update({ totp: false });
          } else {
            setSetup(await webPost<Enrollment>("account/totp/start", { password }));
          }
          form.reset();
        }, user.totp ? "二次认证已关闭。" : "");
      }}>
      <h3 className="m-0 text-sm font-semibold">Authenticator 二次认证 · {user.totp ? "已开启" : "未开启"}</h3>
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
            ? "关闭后，登录将不再需要验证器。原有的恢复码也会失效。"
            : "开启后，除了登录密码和加法验证码，还需要输入手机验证器生成的动态验证码。"}</p>
          <CurrentPassword />
          {user.totp && <Input label="动态验证码或恢复码" name="code" autoComplete="one-time-code" required />}
        </>
      )}
      {notice}
      <div className="flex gap-2">
        <Button type="submit" variant={user.totp ? "danger" : "primary"} loading={busy}>
          {setup ? "验证并绑定" : user.totp ? "关闭二次认证" : "绑定 Authenticator"}
        </Button>
        {setup && <Button disabled={busy} onClick={() => setSetup(undefined)}>取消</Button>}
      </div>
    </form>
  );
}
