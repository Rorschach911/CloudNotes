import { Badge, Button, Input } from "@cloudnotes/ui";
import { useState } from "react";
import { formatDateTime } from "@/lib/format";
import { webPost, type WebUser } from "@/lib/web";
import {
  getNewPassword, hint, NewPassword, row, section, usage, useAction, Username, useResource, useWebAccount,
} from "./shared";

interface Device {
  id: string;
  device: string;
  current: boolean;
  last_active: number;
  username?: string;
}

export function Devices() {
  const { user } = useWebAccount();
  const [all, setAll] = useState(false);
  return (
    <section className={section}>
      {user.admin && (
        <label className="flex items-center gap-2 text-sm">
          <input type="checkbox" checked={all} onChange={(event) => setAll(event.target.checked)} />
          查看所有用户的登录设备
        </label>
      )}
      <DeviceList key={String(all)} path={all && user.admin ? "admin/devices" : "devices"} />
    </section>
  );
}

function DeviceList({ path }: { path: string }) {
  const devices = useResource<Device[]>(path);
  const { busy, notice, run } = useAction();
  return (
    <>
      <div className={row}>
        <h3 className="m-0 text-sm font-semibold">登录设备</h3>
        <Button size="sm" onClick={() => void devices.refresh()} disabled={devices.loading || busy}>刷新列表</Button>
      </div>
      {devices.notice}
      {notice}
      {devices.data?.map((device) => (
        <div key={device.id} className={row + " border-t border-[var(--cn-border)] pt-3"}>
          <div className="min-w-36 flex-1 space-y-1">
            <div className="break-all text-sm">{device.username && <strong>{device.username} · </strong>}{device.device}</div>
            <p className={hint}>最近活动 · {formatDateTime(device.last_active)}</p>
          </div>
          {device.current
            ? <Badge variant="success">当前设备</Badge>
            : <Button variant="danger" size="sm" disabled={busy || devices.loading} onClick={() => {
              if (!window.confirm("确定退出这台设备的登录会话吗？")) return;
              void run(async () => {
                await webPost(path + "/revoke", { id: device.id });
                await devices.refresh();
              }, "已退出该设备。");
            }}>退出设备</Button>}
        </div>
      ))}
    </>
  );
}

interface ManagedUser extends WebUser { disabled: boolean }

function Quota({ value = 0 }: { value?: number }) {
  return <Input type="number" name="quota_mb" label="存储配额（MiB）" min={0} max={1048576}
    step={1} required defaultValue={value} hint="填 0 表示不限容量，单个账号最多可设 1,048,576 MiB。" />;
}

function CreateUser({ refresh }: { refresh: () => Promise<void> }) {
  const { busy, notice, run } = useAction();
  return (
    <form className={section} onSubmit={(event) => {
      event.preventDefault();
      const form = event.currentTarget;
      const data = new FormData(form);
      void run(async () => {
        await webPost("admin/users/create", {
          username: String(data.get("username")).trim(),
          password: getNewPassword(data),
          quota_mb: Number(data.get("quota_mb")),
        });
        form.reset();
        await refresh();
      }, "账号已创建，用户首次登录时必须修改密码。");
    }}>
      <h3 className="m-0 text-sm font-semibold">创建普通账号</h3>
      <Username />
      <NewPassword label="临时登录密码" />
      <Quota />
      {notice}
      <Button type="submit" variant="primary" loading={busy}>创建账号</Button>
    </form>
  );
}

function UserRow({ account, refresh }: { account: ManagedUser; refresh: () => Promise<void> }) {
  const { user } = useWebAccount();
  const [mode, setMode] = useState<"view" | "edit" | "delete">("view");
  const { busy, notice, run, clearNotice } = useAction();
  const canManage = user.admin && !account.admin && account.id !== user.id;
  return (
    <div className="space-y-3 border-t border-[var(--cn-border)] pt-3">
      <div className={row}>
        <div className="min-w-36 flex-1">
          <div className="flex flex-wrap items-center gap-2 text-sm">
            <strong className="break-all">{account.username}</strong>
            {account.admin && <Badge>管理员</Badge>}
            {account.totp && <Badge variant="success">已绑定验证器</Badge>}
            {account.must_change && <Badge>待改密</Badge>}
            {account.disabled && <Badge>已停用</Badge>}
          </div>
          <p className={hint}>{usage(account)}</p>
        </div>
        {canManage && (
          <Button size="sm" onClick={() => {
            clearNotice();
            setMode(mode === "view" ? "edit" : "view");
          }} disabled={busy}>{mode === "view" ? "管理" : "取消"}</Button>
        )}
      </div>
      {canManage && mode === "edit" && (
        <form className="space-y-3" onSubmit={(event) => {
          event.preventDefault();
          const data = new FormData(event.currentTarget);
          void run(async () => {
            const username = String(data.get("username")).trim();
            const password = data.get("new_password") ? getNewPassword(data) : undefined;
            const disabled = data.has("disabled");
            const reset_totp = data.has("reset_totp");
            if ((username !== account.username || password || disabled !== account.disabled || reset_totp)
              && !window.confirm(`确定更改「${account.username}」的登录设置吗？这可能会使该用户的设备退出登录。`)) return;
            await webPost("admin/users/update", {
              id: account.id, username: username === account.username ? undefined : username,
              quota_mb: Number(data.get("quota_mb")),
              disabled, password, reset_totp,
            });
            setMode("view");
            await refresh();
          });
        }}>
          <Username current={account.username} />
          <Quota value={account.quota_mb} />
          <NewPassword label="重置登录密码（选填，留空保持不变）" optional />
          <p className={hint}>重置后，用户必须修改登录密码。</p>
          <div className="flex flex-wrap gap-4 text-xs">
            <label><input type="checkbox" name="disabled" defaultChecked={account.disabled} /> 停用账号</label>
            {account.totp && <label><input type="checkbox" name="reset_totp" /> 解绑 Authenticator</label>}
          </div>
          <div className={row}>
            <Button variant="primary" loading={busy} type="submit">保存账号设置</Button>
            <Button variant="danger" disabled={busy} onClick={() => {
              clearNotice();
              setMode("delete");
            }}>删除用户</Button>
          </div>
        </form>
      )}
      {canManage && mode === "delete" && (
        <form className="space-y-3" onSubmit={(event) => {
          event.preventDefault();
          const form = event.currentTarget;
          const password = new FormData(form).get("password");
          void run(async () => {
            form.reset();
            await webPost("admin/users/delete", { id: account.id, password });
            setMode("view");
            await refresh();
          });
        }}>
          <p className="break-all text-sm text-[var(--cn-danger)]">
            将永久删除「{account.username}」及其服务器上的笔记与附件，并退出该用户的所有设备。此操作无法撤销。
          </p>
          <input type="hidden" name="username" value={user.username} autoComplete="username" />
          <Input label="超级管理员登录密码" type="password" name="password" autoComplete="current-password" required />
          <Button type="submit" variant="danger" loading={busy}>确认永久删除</Button>
        </form>
      )}
      {notice}
    </div>
  );
}

export function Users() {
  const users = useResource<ManagedUser[]>("admin/users");
  return (
    <>
      <CreateUser refresh={users.refresh} />
      <section className={section}>
        <div className={row}>
          <h3 className="m-0 text-sm font-semibold">已有账号</h3>
          <Button size="sm" disabled={users.loading} onClick={() => void users.refresh()}>刷新列表</Button>
        </div>
        {users.notice}
        {users.data?.map((item) => <UserRow key={item.id + ":" + item.username} account={item} refresh={users.refresh} />)}
      </section>
    </>
  );
}
