import { Badge, Button, Input } from "@cloudnotes/ui";
import { useQuery } from "@tanstack/react-query";
import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { formatDateTime } from "@/lib/format";
import { formatAppError } from "@/lib/ipc";
import { webGet, webPost, webSessionGeneration } from "@/lib/web";
import { useSecurityStore } from "@/stores/securityStore";
import { hint, row, section, useAction, useWebAccount } from "./shared";

interface SecurityEvent {
  id: string;
  at: number;
  username: string;
  ip: string;
  device: string;
  event: string;
  alert: boolean;
  success: boolean;
  login?: boolean;
}

interface LogResponse { events: SecurityEvent[]; unread: number }

export function filterSecurityLog(records: SecurityEvent[], query: string, result: string, warnings: boolean) {
  const needle = query.trim().toLowerCase();
  return records.filter((item) => {
    if (warnings && !item.alert) return false;
    if (result === "failed" && item.success) return false;
    if (result === "login" && !item.login) return false;
    if (result === "successful" && (!item.login || !item.success)) return false;
    return !needle || [item.username, item.ip, item.device, item.event, formatDateTime(item.at)]
      .some((value) => value?.toLowerCase().includes(needle));
  });
}

function useSecurityLog(all: boolean, poll = false) {
  const { user } = useWebAccount();
  const path = all && user.admin ? "admin/logs" : "account/security";
  const log = useQuery({
    queryKey: [path, user.id, webSessionGeneration()],
    queryFn: () => webGet<LogResponse>(path),
    refetchInterval: poll ? 60_000 : false,
    refetchOnWindowFocus: true,
    gcTime: 0,
  });
  const { run, busy, notice } = useAction();
  const events = Array.isArray(log.data?.events) ? log.data.events : [];
  const unread = all ? 0 : log.data?.unread ?? 0;
  const markRead = unread > 0 && (
    <Button size="sm" loading={busy} disabled={log.isFetching} onClick={() => void run(async () => {
      await webPost("account/security/read");
      await log.refetch();
    })}>全部标为已读</Button>
  );
  return { log, events, unread, markRead, notice };
}

function LogEntry({ item }: { item: SecurityEvent }) {
  return (
    <li className="space-y-1 break-all border-t border-[var(--cn-border)] py-2">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        {item.alert && <Badge variant="warning">安全警告</Badge>}
        <strong>{item.event}</strong>
        <Badge variant={item.success ? "success" : "danger"}>{item.success ? "成功" : "失败"}</Badge>
      </div>
      <p className="m-0 text-xs">{formatDateTime(item.at)} · {item.username || "未知用户"}</p>
      <p className={hint}>IP {item.ip || "未知"} · {item.device || "未知设备"}</p>
    </li>
  );
}

export function SecurityLog() {
  const { user } = useWebAccount();
  const [all, setAll] = useState(false);
  const [warnings, setWarnings] = useState(false);
  const [query, setQuery] = useState("");
  const [result, setResult] = useState("all");
  const [limit, setLimit] = useState(20);
  const { log, events: records, unread, markRead, notice } = useSecurityLog(all);
  const events = filterSecurityLog(records, query, result, warnings);
  const supportsLoginFilter = records.some((item) => item.login !== undefined);
  return (
    <section className={section}>
      <div className={row}>
        <h3 className="m-0 text-sm font-semibold">{all ? "全部用户" : "我的"}登录日志</h3>
        <Button size="sm" disabled={log.isFetching} onClick={() => void log.refetch()}>刷新</Button>
      </div>
      <div className="grid gap-2 sm:grid-cols-[1fr_auto]">
        <Input type="search" aria-label="搜索登录日志" placeholder="账号、IP、设备、日期或事件"
          value={query} onChange={(e) => { setQuery(e.target.value); setLimit(20); }} />
        <select aria-label="筛选日志结果" value={result}
          className="min-h-9 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 text-sm"
          onChange={(e) => { setResult(e.target.value); setLimit(20); }}>
          <option value="all">全部事件</option>
          {supportsLoginFilter && <option value="login">登录记录</option>}
          {supportsLoginFilter && <option value="successful">登录成功</option>}
          <option value="failed">验证失败</option>
        </select>
      </div>
      <div className="flex flex-wrap gap-4 text-sm">
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={warnings} onChange={(e) => {
            setWarnings(e.target.checked);
            setLimit(20);
          }} />仅看安全警告
        </label>
        {user.admin && <label className="flex items-center gap-2">
          <input type="checkbox" checked={all} onChange={(e) => {
            setAll(e.target.checked);
            setLimit(20);
          }} />查看所有用户
        </label>}
        {log.data && <span className={hint} role="status">共 {events.length} 条</span>}
      </div>
      {unread > 0 && <div className={row}>
        <Badge variant="warning">{unread} 条未读安全警告</Badge>
        {markRead}
      </div>}
      {notice}
      {log.isPending && <p role="status" className={hint}>正在加载登录日志…</p>}
      {log.error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{formatAppError(log.error)}</p>}
      {log.data && !events.length && <p className={hint}>{records.length ? "没有符合筛选条件的记录。" : "暂无登录日志。"}</p>}
      <ol className="m-0 list-none p-0">
        {events.slice(0, limit).map((item) => <LogEntry key={item.id} item={item} />)}
      </ol>
      {events.length > limit && <Button size="sm" onClick={() => setLimit(limit + 20)}>查看更多</Button>}
    </section>
  );
}

export function SecurityAlert() {
  const { user } = useWebAccount();
  const unlocked = useSecurityStore((s) => !s.onboardingActive && s.status?.lock_state === "unlocked");
  return unlocked && !user.must_change ? <AlertCard key={user.id} /> : null;
}

function AlertCard() {
  const { log, events, unread, markRead, notice } = useSecurityLog(false, true);
  const [dismissed, setDismissed] = useState<string>();
  const [expanded, setExpanded] = useState(false);
  const warnings = events.filter((item) => item.alert).slice(0, unread);
  const latest = warnings[0]?.id;
  if (!unread || !latest || latest === dismissed) return null;
  return (
    <aside className={section + " fixed right-4 bottom-6 z-[var(--cn-z-popover)] w-[min(22rem,calc(100vw-2rem))] shadow-lg"}
      aria-label="账号安全通知">
      <div role="status" className="flex items-center gap-2 text-sm font-semibold">
        <TriangleAlert size={16} className="text-[var(--cn-warning)]" />
        {unread} 条未读安全警告
      </div>
      {expanded && (
        <>
          <ol className="m-0 max-h-[40vh] list-none overflow-y-auto p-0">
            {warnings.map((item) => <LogEntry key={item.id} item={item} />)}
          </ol>
          {notice}
          {log.error && <p role="alert" className={hint}>{formatAppError(log.error)}</p>}
        </>
      )}
      <div className={row}>
        {expanded ? markRead : (
          <Button size="sm" variant="primary" onClick={() => setExpanded(true)}>查看警告</Button>
        )}
        <Button size="sm" onClick={() => {
          setDismissed(latest);
          setExpanded(false);
        }}>稍后查看</Button>
      </div>
    </aside>
  );
}
