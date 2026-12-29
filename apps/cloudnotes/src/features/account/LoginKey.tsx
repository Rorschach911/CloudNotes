import { Button, Input } from "@cloudnotes/ui";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { useEffect, useState } from "react";
import { nativeShell } from "@/lib/connection";
import { formatDateTime } from "@/lib/format";
import { updateRememberedAccount } from "@/lib/loginMemory";
import { webPost, type WebUser } from "@/lib/web";
import { keyDeadline, keyDurations, keyExpired, localDeadline } from "./keyExpiry";
import { CurrentPassword, hint, loginMethods, onlyLoginMethod, section, useAction, useWebAccount } from "./shared";

export async function saveLoginKey(key: string) {
  const name = "cloudnotes-login.cnkey";
  if (nativeShell()) {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("remote_save_file", { name, bytesBase64: btoa(key) });
    return;
  }
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([key], { type: "application/octet-stream" }));
  link.download = name;
  try {
    link.click();
  } finally {
    window.setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
  }
}

function Deadline({ user }: { user: WebUser }) {
  if (user.key_expires_at == null) return <p className={hint}>当前密钥永久有效。</p>;
  const expired = keyExpired(user);
  return (
    <p className={expired ? "m-0 text-xs text-[var(--cn-danger)]" : hint}>
      {expired ? "已过期" : "有效至"} · {formatDateTime(user.key_expires_at)}（本机时间）
      {expired && "。已过期的密钥无法延期，请重新生成。"}
    </p>
  );
}

function KeyBackup({ secret, close }: { secret: string; close: () => void }) {
  const { user } = useWebAccount();
  const { busy, notice, run } = useAction();
  const copy = () => void run(async () => {
    try {
      if (nativeShell()) await writeText(secret);
      else await navigator.clipboard.writeText(secret);
    } catch {
      throw new Error("当前环境无法自动复制，请选中密钥手动复制。");
    }
  }, "已复制密钥。使用后请清空剪贴板。");
  return (
    <section className={section}>
      <h3 className="m-0 text-sm font-semibold">请立即保存登录密钥</h3>
      <Deadline user={user} />
      <p className={hint}>密钥仅显示一次。请将文件保存在安全位置，仅在自己的设备上导入，切勿分享。</p>
      <code className="block select-text break-all rounded-lg bg-[var(--cn-bg-surface)] p-3 text-sm">{secret}</code>
      <div className="flex flex-wrap gap-2">
        <Button disabled={busy} onClick={() => void run(() => saveLoginKey(secret))}>下载密钥文件</Button>
        <Button disabled={busy} onClick={copy}>复制密钥</Button>
      </div>
      {notice}
      <p className={hint}>{loginMethods(user).includes("key")
        ? "旧密钥已失效。请在每台设备的登录页导入新密钥。"
        : "保存后，请在上方勾选登录密钥并保存登录方式。登录时可导入 .cnkey 文件或粘贴密钥。"}</p>
      <Button variant="primary" disabled={busy} onClick={close}>我已安全保存</Button>
    </section>
  );
}

type KeyAction = "create" | "expiry" | "revoke";

function ExpiryFields({ action, user }: { action: KeyAction; user: WebUser }) {
  const mustChoose = action === "expiry" || user.key_expires_at != null;
  const [preset, setPreset] = useState(mustChoose ? "" : "never");
  const required = loginMethods(user).includes("key");
  return (
    <>
      <label className="flex min-w-0 flex-col gap-1 text-sm">
        {action === "expiry" ? "新的有效期" : "密钥有效期"}
        <select required name="duration" value={preset} onChange={(event) => setPreset(event.target.value)}
          className="h-10 w-full min-w-0 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2">
          {mustChoose && <option value="" disabled>请选择新有效期</option>}
          <option value="never">永久有效</option>
          {[...keyDurations].map(([minutes, label]) => <option key={minutes} value={minutes}>{label}</option>)}
          <option value="custom">自定义到期时间</option>
        </select>
      </label>
      {preset === "custom" && (
        <Input type="datetime-local" name="deadline" label="到期时间（本机时间）"
          min={localDeadline(Date.now() + 60_000)} required />
      )}
      {keyDurations.has(Number(preset)) && <p className={hint}>从提交时开始计算有效期。</p>}
      {required && preset && preset !== "never" && (
        <p role="alert" className="m-0 text-xs leading-relaxed text-[var(--cn-warning)]">
          {onlyLoginMethod(user, "key") ? "密钥是唯一的登录方式。" : "组合登录必须同时验证密钥。"}
          到期后将无法按当前方式登录，请提前续期或更换登录方式。
        </p>
      )}
    </>
  );
}

export function LoginKey() {
  const { user, update } = useWebAccount();
  const { busy, notice, run, clearNotice } = useAction();
  const [secret, setSecret] = useState("");
  const [mode, setMode] = useState<KeyAction>();
  const expired = keyExpired(user);
  useEffect(() => {
    if (expired) {
      setSecret("");
      setMode((previous) => previous === "expiry" ? undefined : previous);
    }
  }, [expired]);
  const onlyKey = onlyLoginMethod(user, "key");
  const action = user.has_key ? mode : "create";
  const choose = (next?: KeyAction) => { clearNotice(); setMode(next); };
  const generate = user.has_key ? "重新生成密钥" : "生成登录密钥";
  if (secret && !expired) return <KeyBackup secret={secret} close={() => setSecret("")} />;
  return (
    <section className={section}>
      <h3 className="m-0 text-sm font-semibold">登录密钥 · {user.has_key ? expired ? "已过期" : "已生成" : "未生成"}</h3>
      {user.has_key && <Deadline user={user} />}
      <p className={hint}>{user.has_key
        ? "每个账号只有一把有效密钥，重新生成会使旧密钥立即失效。"
        : "生成并保存密钥后，在上方启用密钥登录，即可将同一份文件导入多台设备。"}</p>
      {onlyKey && <p className={hint}>这是当前唯一的登录方式。请先保存其他登录方式，再撤销密钥。</p>}
      {action ? (
        <form key={action} className="space-y-3" onSubmit={(event) => {
          event.preventDefault();
          const data = new FormData(event.currentTarget);
          const password = data.get("password");
          void run(async () => {
            if (action === "revoke") {
              if (onlyKey || !user.has_key) return;
              const account = await webPost<WebUser>("account/key/revoke", { password });
              await updateRememberedAccount(account, true);
              update(account);
            } else {
              const expires_at = keyDeadline(String(data.get("duration")), String(data.get("deadline") ?? ""));
              if (action === "expiry") {
                if (keyExpired(user)) throw new Error("密钥已过期，请重新生成。");
                update(await webPost<WebUser>("account/key/expiry", { password, expires_at }));
              } else {
                // Keep the one-time credential out of the shared session object.
                const { key, ...account } = await webPost<WebUser & { key: string }>(
                  "account/key/create", { password, expires_at },
                );
                await updateRememberedAccount(account, true);
                setSecret(key);
                update(account);
              }
            }
            setMode(undefined);
          }, action === "revoke" ? "登录密钥已撤销。" : action === "expiry" ? "密钥有效期已更新。" : "");
        }}>
          {action !== "revoke" && <ExpiryFields user={user} action={action} />}
          {action === "expiry" && <p className={hint}>修改有效期会同步到所有设备，原密钥无需重新导入。</p>}
          {action === "revoke" && <p className="text-sm text-[var(--cn-danger)]">撤销后，所有设备都将无法再使用此密钥登录。</p>}
          <p className={hint}>提交后，其他设备将退出登录，个人 MCP 授权也会撤销。</p>
          <CurrentPassword />
          <div className="flex flex-wrap gap-2">
            <Button type="submit" variant={action === "revoke" ? "danger" : "primary"} loading={busy}>
              {action === "revoke" ? "确认撤销密钥" : action === "expiry" ? "保存有效期" : generate}
            </Button>
            {user.has_key && <Button disabled={busy} onClick={() => choose()}>取消</Button>}
          </div>
        </form>
      ) : (
        <div className="flex flex-wrap gap-2">
          {!expired && <Button disabled={busy} onClick={() => choose("expiry")}>修改有效期</Button>}
          <Button disabled={busy} onClick={() => choose("create")}>{generate}</Button>
          {!onlyKey && <Button variant="danger" disabled={busy} onClick={() => choose("revoke")}>撤销密钥</Button>}
        </div>
      )}
      {notice}
    </section>
  );
}
