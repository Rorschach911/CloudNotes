import { Input } from "@cloudnotes/ui";
import { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import { formatBytes } from "@/lib/format";
import { formatAppError } from "@/lib/ipc";
import { passwordRule, validPassword } from "@/lib/password";
import { webGet, type LoginMethod, type WebUser } from "@/lib/web";

export const WebAccountContext = createContext<{
  user: WebUser;
  update: (changes: Partial<WebUser>) => void;
} | null>(null);

export function useWebAccount() {
  const account = useContext(WebAccountContext);
  if (!account) throw new Error("请先登录 CloudNotes。");
  return account;
}

export const section = "space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4";
export const hint = "m-0 text-xs leading-relaxed text-[var(--cn-text-secondary)]";
export const row = "flex flex-wrap items-center justify-between gap-2";

export function usage(user: WebUser) {
  return `已用 ${formatBytes(user.used_bytes)} · ${user.quota_mb ? `配额 ${user.quota_mb} MiB` : "不限容量"}`;
}

export function loginMethods(user: WebUser): LoginMethod[] {
  return user.login_methods ?? (user.totp ? ["password", "totp"] : ["password"]);
}

export function onlyLoginMethod(user: WebUser, method: LoginMethod) {
  const methods = loginMethods(user);
  return methods.length === 1 && methods[0] === method;
}

export function useAction() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  function clearNotice() {
    setMessage("");
    setError("");
  }
  async function run(action: () => Promise<void>, success = "") {
    if (busy) return;
    setBusy(true);
    clearNotice();
    try {
      await action();
      setMessage(success);
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  }
  const notice = error
    ? <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>
    : message && <p role="status" className="text-xs text-[var(--cn-success)]">{message}</p>;
  return { busy, run, notice, clearNotice };
}

export function useResource<T>(path: string) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const revision = useRef(0);
  const refresh = useCallback(async () => {
    const current = ++revision.current;
    setLoading(true);
    setError("");
    try {
      const value = await webGet<T>(path);
      if (current === revision.current) setData(value);
    } catch (err) {
      if (current === revision.current) setError(formatAppError(err));
    } finally {
      if (current === revision.current) setLoading(false);
    }
  }, [path]);
  useEffect(() => {
    setData(undefined);
    void refresh();
    return () => { revision.current++; };
  }, [refresh]);
  const notice = error
    ? <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>
    : loading && <p role="status" className={hint}>正在加载…</p>;
  return { data, setData, refresh, loading, notice };
}

export function Username({ current }: { current?: string }) {
  return <Input label="用户名" name="username" autoComplete="username" defaultValue={current}
    autoCapitalize="none" spellCheck={false} required
    hint="2 至 40 个字符，支持中文、英文字母、数字、点、下划线和短横线。忽略大小写。" />;
}

export function CurrentPassword() {
  return <Input label="当前登录密码" name="password" type="password" autoComplete="current-password" required />;
}

export function NewPassword({ label = "新登录密码", optional = false }: { label?: string; optional?: boolean }) {
  return <Input label={label} name="new_password" type="password" autoComplete="new-password"
    required={!optional} hint={passwordRule} />;
}

export function getNewPassword(form: FormData) {
  const value = String(form.get("new_password") ?? "");
  if (!validPassword(value)) throw new Error(passwordRule);
  if (new TextEncoder().encode(value).length > 256) throw new Error("登录密码最多 256 字节。");
  return value;
}
