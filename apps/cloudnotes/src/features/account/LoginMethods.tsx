import { Button } from "@cloudnotes/ui";
import { useEffect, useState } from "react";
import { webPost, type LoginMethod, type WebUser } from "@/lib/web";
import { formatDateTime } from "@/lib/format";
import { keyExpired } from "./keyExpiry";
import { CurrentPassword, hint, loginMethods, section, useAction, useWebAccount } from "./shared";

const methods: LoginMethod[] = ["password", "totp", "key"];
const names: Record<LoginMethod, string> = {
  password: "登录密码", totp: "Authenticator 动态验证码", key: "登录密钥",
};

function prerequisite(user: WebUser, method: LoginMethod) {
  if (method === "totp" && !user.totp) return "请先在下方绑定验证器";
  if (method === "key" && !user.has_key) return "请先在下方生成密钥";
  if (method === "key" && keyExpired(user)) return "密钥已过期，请在下方重新生成";
}

export function validSelection(user: WebUser, selected: LoginMethod[]) {
  return selected.length > 0 && selected.length <= 2 && new Set(selected).size === selected.length
    && selected.every((method) => !prerequisite(user, method));
}

export function LoginMethods() {
  const { user, update } = useWebAccount();
  const { busy, notice, run, clearNotice } = useAction();
  const current = loginMethods(user);
  const expired = keyExpired(user);
  const [draft, setDraft] = useState<LoginMethod[]>();
  // Binding or revoking a credential can change the active methods on the server.
  const active = current.join(",");
  useEffect(() => setDraft(undefined), [active, user.totp, user.has_key]);
  const selected = draft ?? current;
  const changed = methods.some((method) => selected.includes(method) !== current.includes(method));
  const canSave = changed && validSelection(user, selected);

  return (
    <form className={section} onSubmit={(event) => {
      event.preventDefault();
      if (!canSave || !validSelection(user, selected)) return;
      const form = event.currentTarget;
      const password = new FormData(form).get("password");
      void run(async () => {
        update(await webPost<WebUser>("account/login-methods", { password, methods: selected }));
        form.reset();
      }, "登录方式已保存。");
    }}>
      <h3 className="m-0 text-sm font-semibold">登录方式</h3>
      <p className="m-0 text-sm">当前使用{current.map((method) => names[method]).join(" + ")}</p>
      <p className={hint}>请选择一种或两种。选择两种时，每次登录都必须同时通过两项验证。登录后直接进入笔记，手动锁定或超时后用 PIN 解锁。</p>
      <fieldset className="m-0 space-y-2 border-0 p-0" disabled={busy}>
        <legend className="sr-only">选择登录方式</legend>
        {methods.map((method) => {
          const reason = prerequisite(user, method);
          const checked = selected.includes(method);
          return (
            <label key={method} className="flex flex-wrap items-center gap-2 text-sm">
              <input type="checkbox" value={method} checked={checked}
                disabled={!checked && (!!reason || selected.length >= 2)}
                onChange={() => {
                  clearNotice();
                  setDraft(checked ? selected.filter((entry) => entry !== method) : [...selected, method]);
                }} />
              {names[method]}
              {reason && <span className={hint}>{reason}</span>}
            </label>
          );
        })}
      </fieldset>
      {selected.length === 0 && <p role="alert" className={hint}>请至少保留一种登录方式。</p>}
      {selected.length === 2 && <p className={hint}>要更换登录方式，请先取消一项。</p>}
      {selected.includes("key") && user.key_expires_at != null && (
        <p role="alert" className="m-0 text-xs leading-relaxed text-[var(--cn-warning)]">
          {expired ? "密钥已过期，请重新生成或取消勾选后保存其他登录方式。"
            : (selected.length === 1 ? "仅使用密钥登录时，" : "组合登录需要两项验证，") +
              "密钥将于 " + formatDateTime(user.key_expires_at) + "（本机时间）到期。请提前续期或更换登录方式。"}
        </p>
      )}
      {!selected.includes("password") && <p className={hint}>关闭密码登录后，更改账号安全设置仍需当前登录密码，请妥善保存。</p>}
      {canSave && (
        <>
          <p className={hint}>保存后，其他设备将退出登录，个人 MCP 授权也会撤销。</p>
          <CurrentPassword />
          <Button type="submit" variant="primary" loading={busy}>保存登录方式</Button>
        </>
      )}
      {notice}
    </form>
  );
}
