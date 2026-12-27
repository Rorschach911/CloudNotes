import { Button } from "@cloudnotes/ui";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { useState } from "react";
import { nativeShell } from "@/lib/connection";
import { webPost, type WebUser } from "@/lib/web";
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

export function LoginKey() {
  const { user, update } = useWebAccount();
  const { busy, notice, run } = useAction();
  const [secret, setSecret] = useState("");
  const onlyKey = onlyLoginMethod(user, "key");
  if (secret) return <KeyBackup secret={secret} close={() => setSecret("")} />;
  return (
    <form className={section} onSubmit={(event) => {
      event.preventDefault();
      const form = event.currentTarget;
      const revoke = (event.nativeEvent as SubmitEvent).submitter?.getAttribute("value") === "revoke";
      if (revoke && (!user.has_key || onlyKey)) return;
      if (user.has_key && !window.confirm(revoke
        ? "撤销后，所有设备上的旧密钥均无法再用于登录。确定撤销吗？"
        : "重新生成后，旧密钥立即失效。请保存新密钥并在所有设备上重新导入。确定继续吗？")) return;
      const password = new FormData(form).get("password");
      void run(async () => {
        if (revoke) {
          update(await webPost<WebUser>("account/key/revoke", { password }));
        } else {
          // Keep the one-time credential out of the shared session object.
          const { key, ...account } = await webPost<WebUser & { key: string }>("account/key/create", { password });
          setSecret(key);
          update(account);
        }
        form.reset();
      }, revoke ? "登录密钥已撤销。" : "");
    }}>
      <h3 className="m-0 text-sm font-semibold">登录密钥 · {user.has_key ? "已生成" : "未生成"}</h3>
      <p className={hint}>{user.has_key
        ? "每个账号只有一把有效密钥，重新生成会使旧密钥立即失效。"
        : "生成并保存密钥后，在上方启用密钥登录，即可将同一份文件导入多台设备。"}</p>
      {onlyKey && <p className={hint}>这是当前唯一的登录方式。请先保存其他登录方式，再撤销密钥。</p>}
      <p className={hint}>生成或撤销密钥时，其他设备将退出登录，个人 MCP 授权也会撤销。</p>
      <CurrentPassword />
      <div className="flex flex-wrap gap-2">
        <Button type="submit" variant="primary" loading={busy}>{user.has_key ? "重新生成密钥" : "生成登录密钥"}</Button>
        {user.has_key && !onlyKey && (
          <Button type="submit" variant="danger" disabled={busy} value="revoke">撤销密钥</Button>
        )}
      </div>
      {notice}
    </form>
  );
}
