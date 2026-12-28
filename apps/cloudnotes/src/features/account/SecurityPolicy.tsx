import { Button, Input } from "@cloudnotes/ui";
import { webPost } from "@/lib/web";
import { CurrentPassword, hint, row, section, useAction, useResource } from "./shared";

interface Policy {
  password_limit: number;
  password_retry_seconds?: number;
  totp_limit: number;
  recovery_limit: number;
  lock_minutes: number;
}

export function SecurityPolicy() {
  const policy = useResource<Policy>("admin/security");
  const { run, busy, notice, clearNotice } = useAction();
  return (
    <section className={section}>
      <div className={row}>
        <h3 className="m-0 text-sm font-semibold">IP 封禁策略</h3>
        <Button size="sm" disabled={busy || policy.loading} onClick={() => {
          clearNotice();
          void policy.refresh();
        }}>刷新</Button>
      </div>
      <p className={hint}>同一 IP 的连续失败次数达到任一阈值时，将暂停该 IP 对所有账号的登录和密码找回。每项阈值可设 1 至 100 次。</p>
      {policy.notice}
      {policy.data && (
        <form className="space-y-3" key={JSON.stringify(policy.data)} onSubmit={(event) => {
          event.preventDefault();
          const form = event.currentTarget;
          const data = new FormData(form);
          void run(async () => {
            const result = await webPost<Policy>("admin/security", {
              password_limit: Number(data.get("password_limit")),
              password_retry_seconds: data.has("password_retry_seconds")
                ? Number(data.get("password_retry_seconds")) : undefined,
              totp_limit: Number(data.get("totp_limit")),
              recovery_limit: Number(data.get("recovery_limit")),
              lock_minutes: Number(data.get("lock_minutes")),
              password: data.get("password"),
            });
            form.reset();
            policy.setData(result);
          }, "IP 封禁策略已保存。");
        }}>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Input type="number" label="用户名或密码错误次数" name="password_limit" min={1} max={100}
              step={1} required defaultValue={policy.data.password_limit} />
            <Input type="number" label="Authenticator 登录错误次数" name="totp_limit" min={1} max={100}
              step={1} required defaultValue={policy.data.totp_limit} />
            <Input type="number" label="找回密码匹配错误次数" name="recovery_limit" min={1} max={100}
              step={1} required defaultValue={policy.data.recovery_limit} />
            <Input type="number" label="封禁时长（分钟）" name="lock_minutes" min={1} max={1440}
              step={1} required defaultValue={policy.data.lock_minutes} hint="1 至 1440 分钟" />
          </div>
          {policy.data.password_retry_seconds == null
            ? <p className={hint}>升级服务器后可设置密码错误后的重试等待时间。</p>
            : <Input type="number" label="密码错误后等待时间（秒）" name="password_retry_seconds"
                min={0} max={3600} step={1} required defaultValue={policy.data.password_retry_seconds}
                hint="可设 0 至 3600 秒，0 表示关闭。密码登录失败后，同一 IP 需等待指定秒数才能再次提交密码。等待期间可用其他已启用的方式登录。" />}
          <CurrentPassword />
          <Button type="submit" variant="primary" loading={busy} disabled={policy.loading}>保存封禁策略</Button>
        </form>
      )}
      {notice}
    </section>
  );
}
