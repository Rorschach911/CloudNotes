import type { SyncConflictInfo } from "@cloudnotes/shared-types";
import { Button, IconButton, Modal, useToast } from "@cloudnotes/ui";
import { AlertTriangle, CircleCheck, CloudOff, KeyRound, RefreshCw } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";
import { createPortal } from "react-dom";
import { NewPinFields, readNewPin } from "@/features/lock/PinFields";
import { remoteAddress } from "@/lib/connection";
import { formatDateTime } from "@/lib/format";
import { formatAppError, safeInvoke } from "@/lib/ipc";
import { needsLogin, openOffline, setOfflinePin, syncOffline, useOffline, type OfflineStatus } from "@/lib/offline";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { signInAgain } from "./ConnectionGate";

interface Conflict extends SyncConflictInfo {
  workspaceId: string;
}

function ConflictList({ status, close }: { status: OfflineStatus; close: () => void }) {
  const [conflicts, setConflicts] = useState<Conflict[]>([]);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    void Promise.all(status.ready.map(async workspaceId => {
      const entries = await safeInvoke<SyncConflictInfo[]>("list_sync_conflicts", { workspaceId });
      return entries.map(item => ({ ...item, workspaceId }));
    })).then(result => {
      if (active) setConflicts(result.flat());
    }).catch(err => { if (active) setError(formatAppError(err)); });
    return () => { active = false; };
  }, [status.ready, status.conflicts]);

  async function view(conflict: Conflict) {
    const { workspaceId, page_id: pageId, conflict_block_id: blockId } = conflict;
    const state = useWorkspaceStore.getState();
    try {
      if (state.activeWorkspaceId !== workspaceId) {
        const target = await state.switchWorkspace(workspaceId);
        if (target.is_locked || useWorkspaceStore.getState().activeWorkspaceId !== target.id) return;
        useTabsStore.getState().resetForWorkspace(target.id);
      }
      const node = useWorkspaceStore.getState().pageTree.find(page => page.id === pageId);
      if (!node || node.is_deleted) throw new Error("原文章已移至回收站或已删除，请先检查回收站。");
      useTabsStore.getState().openPage({ workspaceId, pageId, blockId, title: node.title, icon: node.icon });
      useUiStore.getState().setMobileDrawerOpen(false);
      close();
    } catch (err) {
      setError(formatAppError(err));
    }
  }

  return <div className="space-y-2">
    <h4 className="font-semibold">编辑冲突 · {status.conflicts}</h4>
    <p className="text-xs text-[var(--cn-text-secondary)]">打开原文，对照冲突副本合并内容。确认无误后即可删除副本。</p>
    {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
    {conflicts.map(conflict => <button type="button" className="block w-full rounded-md border border-[var(--cn-border)] p-2 text-left text-xs hover:bg-[var(--cn-bg-hover)]"
      key={conflict.workspaceId + conflict.conflict_block_id} onClick={() => void view(conflict)}>
      <span className="block truncate text-[var(--cn-text-muted)]">
        {status.workspaces.find(ws => ws.id === conflict.workspaceId)?.name} · {formatDateTime(conflict.detected_at)}
      </span>
      <span className="block truncate">{conflict.summary || "打开文章查看冲突"}</span>
    </button>)}
  </div>;
}

function LocalPin({ status }: { status: OfflineStatus }) {
  const { pushToast } = useToast();
  const [edit, setEdit] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await setOfflinePin(readNewPin(new FormData(event.currentTarget)));
      setEdit(false);
      pushToast({ title: "已设置本机离线 PIN", variant: "success" });
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  }

  return <div className="space-y-2 border-t border-[var(--cn-border)] pt-3">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <h4 className="flex items-center gap-1 font-medium"><KeyRound size={14} />本机离线 PIN</h4>
      {!edit && <Button size="sm" variant={status.pin ? "ghost" : "primary"} disabled={!status.online || needsLogin(status)}
        onClick={() => setEdit(true)}>{status.pin ? "更改" : "立即设置"}</Button>}
    </div>
    <p className="text-xs leading-relaxed text-[var(--cn-text-secondary)]">
      {status.pin ? "断网重启或锁屏后，可用本机 PIN 解锁缓存。" : "请联网设置 6 位数字 PIN，以便断网重启或锁屏后解锁缓存。"}
      修改或重设服务器 PIN 时，本机 PIN 会同步更新。
    </p>
    {edit && <form onSubmit={save} className="space-y-3">
      <NewPinFields initial={!status.pin} />
      {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
      <div className="flex justify-end gap-2">
        <Button variant="ghost" disabled={busy} onClick={() => setEdit(false)}>取消</Button>
        <Button variant="primary" type="submit" loading={busy}>保存本机 PIN</Button>
      </div>
    </form>}
  </div>;
}

export function offlineLabel(status: OfflineStatus | null, opening: boolean, syncing: boolean, failure: string | null) {
  if (opening) return "正在准备加密缓存";
  if (status && needsLogin(status)) return "请重新登录以同步";
  if (failure || !status) return "离线缓存不可用";
  if (status.conflicts) return `${status.conflicts} 处冲突待查看`;
  const regular = status.workspaces.filter(w => w.key_mode === "shared_master" && !w.is_locked);
  if (!regular.length) return "暂无可缓存的普通空间";
  const ready = regular.filter(w => status.ready.includes(w.id)).length;
  if (!status.online) {
    if (status.pending) return `离线 · ${status.pending} 项待同步`;
    if (ready < regular.length || status.more) return "离线 · 下载未完成";
    return status.error ? "离线 · 同步中断" : "离线 · 使用本机缓存";
  }
  if (status.error) return "同步异常";
  if (ready < regular.length) return `下载中 · ${ready}/${regular.length} 个空间`;
  if (status.pending) return `${status.pending} 项待同步`;
  if (status.more || syncing) return "正在同步";
  return status.pin ? "已同步 · 离线可用" : "已缓存 · 设置本机 PIN";
}

export function OfflineIndicator({ compact = false }: { compact?: boolean }) {
  const { status, syncing, opening, failure, lastSynced } = useOffline();
  const [open, setOpen] = useState(false);
  const [error, setError] = useState("");
  if (!remoteAddress()) return null;
  const regular = status?.workspaces.filter(w => w.key_mode === "shared_master" && !w.is_locked) ?? [];
  const progress = status ? `${regular.filter(w => status.ready.includes(w.id)).length}/${regular.length}` : "";
  const login = status && needsLogin(status);
  const warning = login || failure || status?.conflicts || (status?.online && status.error);
  const Icon = warning ? AlertTriangle : status && !status.online ? CloudOff
    : opening || syncing || status?.pending || status?.more ? RefreshCw : CircleCheck;
  const checking = !!status && status.online && !lastSynced;
  const label = offlineLabel(status, opening, syncing || checking, failure);
  const icon = <Icon size={compact ? 16 : 14} className={`shrink-0 ${Icon === RefreshCw && (opening || syncing) ? "animate-spin" : ""}`}
    style={{ color: warning ? "var(--cn-warning)" : status?.online ? "var(--cn-success)" : undefined }} />;
  const show = () => { setError(""); setOpen(true); };
  const close = () => setOpen(false);
  const problem = error || failure || (!login && status?.error);
  return <>
    {compact ? <IconButton label={`离线同步 · ${label}`} onClick={show}>{icon}</IconButton> :
      <button type="button" className="flex h-8 w-full items-center gap-2 rounded-md px-2 text-xs text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)]"
        aria-label={`离线同步 · ${label}`} onClick={show}>{icon}<span className="truncate">{label}</span></button>}
    {open && createPortal(<Modal open title="离线同步" size="sm" onClose={close}>
      <div className="space-y-4 text-sm">
        <div className="space-y-2">
          <div className="flex items-center gap-2 font-medium">{icon}{label}</div>
          <bdi className="block break-all text-xs text-[var(--cn-text-muted)]">{remoteAddress()}</bdi>
          {status && <>
            <p className="text-xs">普通空间缓存进度 {progress} · {status.pending} 项修改待同步</p>
            {lastSynced && <p className="text-xs text-[var(--cn-text-muted)]">上次同步于 {formatDateTime(lastSynced)}</p>}
          </>}
          {login && <p className="text-xs leading-relaxed text-[var(--cn-warning)]">
            服务器会话已过期或已锁定。可继续编辑本机内容，重新登录原账号后同步。
          </p>}
          {problem && <p role="alert" className="break-words text-xs text-[var(--cn-danger)]">{formatAppError(problem)}</p>}
          {login ? <Button variant="primary" size="sm" onClick={() => void signInAgain().catch(err => setError(formatAppError(err)))}>
            重新登录并保留缓存
          </Button> : <Button size="sm" loading={syncing || opening} onClick={() => void (status ? syncOffline() : openOffline())}>
            {status ? "立即同步" : "重试"}
          </Button>}
        </div>
        {status && <>
          {status.conflicts > 0 && <ConflictList status={status} close={close} />}
          <LocalPin status={status} />
          <p className="text-xs leading-relaxed text-[var(--cn-text-muted)]">
            普通空间下载完成后可离线编辑，联网后自动同步。独立密码空间、账号管理、导出及永久删除需联网。退出登录会移除已同步的本机缓存。
          </p>
        </>}
      </div>
    </Modal>, document.body)}
  </>;
}
