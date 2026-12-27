import { Button } from "@cloudnotes/ui";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Copy, KeyRound, RefreshCw } from "lucide-react";
import { useEffect, useState } from "react";
import { remoteAddress } from "@/lib/connection";
import { formatDateTime } from "@/lib/format";
import { webPost } from "@/lib/web";
import { useSecurityStore } from "@/stores/securityStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { hint, row, section, useAction, useResource } from "./shared";
import {
  DURATIONS, MAX_TTL_MINUTES, PERMISSIONS, UNITS, durationFields, durationMinutes, scheduleExpiry,
  type DurationUnit, type Permission,
} from "./mcpOptions";

interface McpStatus {
  active: boolean;
  workspace_id?: string;
  expires_at?: number;
  ttl_minutes?: number;
  max_ttl_minutes?: number;
  permissions?: Permission[];
  available?: boolean;
}

// Keep HTTP restricted to the same numeric LAN/VPN ranges as native connections.
export function mcpEndpoint(origin: string): string | null {
  let url: URL;
  try {
    url = new URL(origin);
  } catch {
    return null;
  }
  if (url.username || url.password || url.pathname !== "/" || url.search || url.hash) return null;
  if (url.protocol === "http:") {
    const host = url.hostname;
    const [a, b] = host.split(".").map(Number);
    const privateV4 = /^\d+\.\d+\.\d+\.\d+$/.test(host) &&
      (a === 127 || a === 10 || (a === 192 && b === 168) ||
        (a === 172 && b >= 16 && b <= 31) || (a === 100 && b >= 64 && b <= 127));
    const privateV6 = host === "[::1]" || /^\[f[cd][\da-f]{2}:/.test(host);
    if (host !== "localhost" && !privateV4 && !privateV6) return null;
  } else if (url.protocol !== "https:") {
    return null;
  }
  return url.origin + "/mcp";
}

export function PersonalMcp() {
  const unlocked = useSecurityStore((s) => Boolean(s.status?.initialized && s.status.lock_state === "unlocked"));
  const endpoint = mcpEndpoint(remoteAddress() ?? window.location.origin);
  if (!endpoint) return <p role="alert" className={hint}>公网访问个人 MCP 必须使用 HTTPS，请通过安全地址重新登录。</p>;
  // Drop the one-time plaintext token and pending form on every lock transition.
  return <McpGrantPanel key={String(unlocked)} endpoint={endpoint} unlocked={unlocked} />;
}

interface GrantRequest {
  workspace_id: string;
  permissions: Permission[];
  ttl_minutes: number;
}

const field = "flex min-w-0 flex-col gap-1 text-sm";
const control = "h-10 w-full min-w-0 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2";

function GrantForm({ status, blocked, issue }: {
  status: McpStatus;
  blocked: boolean;
  issue: (request: GrantRequest) => void;
}) {
  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const [workspace, setWorkspace] = useState(status.workspace_id ?? "");
  const [permissions, setPermissions] = useState<Permission[]>(status.permissions ?? ["read"]);
  const [duration, setDuration] = useState(() => durationFields(status.ttl_minutes ?? 30));
  const { preset, value, unit } = duration;
  const custom = preset === "custom";
  const minutes = custom ? durationMinutes(value, unit) : Number(preset);
  const max = MAX_TTL_MINUTES / UNITS[unit];
  const selected = workspaces.find((w) => w.id === workspace && !w.is_locked);

  return (
    <form className="grid min-w-0 grid-cols-1 gap-3" onSubmit={(event) => {
      event.preventDefault();
      if (blocked || !minutes || !selected || !permissions.length) return;
      issue({ workspace_id: selected.id, permissions, ttl_minutes: minutes });
    }}>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <label className={field}>
          授权工作区
          <select value={workspace} disabled={blocked} className={control} required
            onChange={(event) => setWorkspace(event.target.value)}>
            <option value="">请选择一个工作区</option>
            {workspaces.map((w) => (
              <option key={w.id} value={w.id} disabled={w.is_locked}>{w.name}{w.is_locked && "（已锁定）"}</option>
            ))}
          </select>
        </label>
        <label className={field}>
          令牌有效期
          <select className={control} value={preset} disabled={blocked}
            onChange={(event) => setDuration({ ...duration, preset: event.target.value })}>
            {[...DURATIONS].map(([ttl, label]) => <option key={ttl} value={ttl}>{label}</option>)}
            <option value="custom">自定义时长</option>
          </select>
        </label>
      </div>
      {custom && (
        <div className="space-y-1">
          <div className="flex items-center gap-2">
            <input aria-label="自定义时长" type="number" inputMode="numeric" min="1" max={max} step="1"
              className={control} required value={value} disabled={blocked} aria-invalid={!minutes}
              onChange={(event) => setDuration({ ...duration, value: event.target.value })} />
            <select aria-label="时长单位" className={control + " max-w-28"} disabled={blocked} value={unit}
              onChange={(event) => setDuration({ ...duration, unit: event.target.value as DurationUnit })}>
              <option value="minutes">分钟</option><option value="hours">小时</option><option value="days">天</option>
            </select>
          </div>
          <p className={minutes ? hint : "text-xs text-[var(--cn-danger)]"}>请输入 1 至 {max} 的整数，最长 1 年（365 天）。</p>
        </div>
      )}
      <fieldset disabled={blocked} className="min-w-0">
        <legend className="mb-2 text-sm">AI 工具权限 <span className={hint}>可多选</span></legend>
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
          {PERMISSIONS.map(({ id, label, detail }) => {
            const checked = permissions.includes(id);
            const emphasis = id === "read"
              ? "border-[var(--cn-accent)] bg-[var(--cn-accent-soft)]"
              : "border-[var(--cn-warning)] bg-[var(--cn-warning-soft)]";
            return (
              <label key={id} className={"flex cursor-pointer items-start gap-2 rounded-lg border p-3 " +
                (checked ? emphasis : "border-[var(--cn-border-strong)] bg-[var(--cn-bg-surface)]")}>
                <input className="mt-0.5 size-4 shrink-0" type="checkbox" checked={checked}
                  onChange={() => setPermissions(checked ? permissions.filter((p) => p !== id) : [...permissions, id])} />
                <span className="text-sm">{label}<span className={hint + " mt-1 block"}>{detail}</span></span>
              </label>
            );
          })}
        </div>
      </fieldset>
      {!permissions.length && <p role="alert" className="text-xs text-[var(--cn-danger)]">请至少选择一项权限。</p>}
      {permissions.includes("write") && <p className="text-xs text-[var(--cn-text-orange)]">写入允许 AI 更改工作区中的笔记，请只授权可信工具。</p>}
      {permissions.includes("export") && <p className="text-xs text-[var(--cn-text-orange)]">即使未勾选读取，导出也允许 AI 获取指定页面的正文。单篇上限 64 KiB，不含附件和引用。</p>}
      <div className={row}>
        <Button type="submit" variant="primary" disabled={blocked || !selected || !minutes || !permissions.length}
          leftIcon={status.active ? <RefreshCw size={15} /> : <KeyRound size={15} />}>
          {status.active ? "按当前设置重新生成" : "授权并生成令牌"}
        </Button>
        {status.active && <span className={hint}>重新生成后，旧令牌立即失效。</span>}
      </div>
    </form>
  );
}

function McpGrantPanel({ endpoint, unlocked }: { endpoint: string; unlocked: boolean }) {
  const { data, setData, loading, notice: statusNotice, refresh } = useResource<McpStatus>("account/mcp");
  const { run, busy, notice } = useAction();
  const [token, setToken] = useState("");
  const current = useWorkspaceStore((s) => s.workspaces.find((w) => w.id === data?.workspace_id));
  const blocked = loading || busy;
  const supported = data?.max_ttl_minutes === MAX_TTL_MINUTES;
  const summary = PERMISSIONS.filter((p) => data?.permissions?.includes(p.id)).map((p) => p.label).join("、");

  useEffect(() => {
    if (!data?.active || !data.expires_at) return;
    return scheduleExpiry(data.expires_at, () => {
      setToken("");
      setData({ active: false, max_ttl_minutes: data.max_ttl_minutes });
    });
  }, [data, setData]);

  const issue = (request: GrantRequest) => {
    if (!unlocked || !supported) return;
    setToken("");
    void run(async () => {
      const { token: issued, ...next } = await webPost<McpStatus & { token: string }>("account/mcp/enable", request);
      setData(next);
      setToken(issued);
    });
  };

  const revoke = () => {
    setToken("");
    void run(async () => {
      await webPost("account/mcp/revoke");
      setData({ active: false, max_ttl_minutes: data?.max_ttl_minutes });
    }, "已撤销个人 MCP 访问。");
  };

  const copy = () => void run(async () => {
    try {
      if (remoteAddress()) await writeText(token);
      else await navigator.clipboard.writeText(token);
    } catch {
      throw new Error("当前环境无法自动复制，请选中令牌手动复制。");
    }
  }, "令牌已复制，请粘贴到可信的 MCP 客户端。");

  return (
    <section className={section}>
      <div className={row}>
        <h3 className="m-0 text-sm font-semibold">个人 MCP · 服务器授权</h3>
        <Button size="sm" disabled={blocked} onClick={() => { setToken(""); void refresh(); }}>刷新状态</Button>
      </div>
      <p className={hint}>每个账号可为一个工作区签发一枚令牌。锁定、退出或关闭客户端、重启服务器后授权仍然有效。
        AI 工具只能使用所选权限，不能运行系统命令。</p>
      {endpoint.startsWith("http:") && <p className={hint}>
        HTTP 会以明文传输令牌和笔记，仅限可信的局域网或 VPN。请勿将服务暴露到公网。
      </p>}
      {statusNotice}
      {data?.active && (
        <div className={row + " rounded-lg bg-[var(--cn-bg-surface)] p-3"}>
          <div className="min-w-0 flex-1 break-all text-sm">
            {data.available === false ? "暂不可用" : "已授权"}{unlocked && current ? " · " + current.name : ""}
            <p className={hint}>{summary || (supported ? "权限未知" : "读取")} · {formatDateTime(data.expires_at)} 到期</p>
          </div>
          <Button disabled={blocked} variant="danger" onClick={revoke}>撤销访问</Button>
        </div>
      )}
      {data && !supported && <p role="alert" className={hint}>请升级 CloudNotes 服务器后再签发令牌。旧版只读令牌仍可撤销。</p>}
      {!unlocked && <p className={hint}>请先解锁保险库和目标工作区，再签发或更换令牌。</p>}
      {data && unlocked && supported && (
        token && data.active ? (
          <div className="space-y-2 rounded-lg bg-[var(--cn-bg-surface)] p-3">
            <p className={hint}>在 MCP 客户端设置请求头 <code>Authorization: Bearer &lt;令牌&gt;</code>。</p>
            <p className={hint}>令牌仅显示一次。请勿分享、截图或粘贴到聊天中。</p>
            <code className="block select-text break-all text-sm">{token}</code>
            <div className={row}>
              <Button leftIcon={<Copy size={14} />} disabled={blocked} onClick={copy}>复制令牌</Button>
              <Button disabled={blocked} onClick={() => setToken("")}>隐藏令牌</Button>
            </div>
          </div>
        ) : <GrantForm key={data.expires_at ?? 0} status={data} blocked={blocked} issue={issue} />
      )}
      {notice}
      <p className={hint}>服务地址 <code className="select-text break-all">{endpoint}</code></p>
      {supported && <p className={hint}>更改登录方式、验证器、登录密钥、登录密码或停用账号时，服务器会撤销令牌。</p>}
    </section>
  );
}
