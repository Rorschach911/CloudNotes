import { Button, Input, useToast } from "@cloudnotes/ui";
import { LockKeyhole } from "lucide-react";
import { useEffect, useState } from "react";
import { flushAllEditors } from "@/lib/editorRegistry";
import { formatDateTime } from "@/lib/format";
import { formatAppError, movePageCrossWorkspace, safeInvoke } from "@/lib/ipc";
import { validPassword, passwordRule } from "@/lib/password";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

type Visit = [number, string | null];

export function PrivateSpacePanel({ workspaceId }: { workspaceId: string }) {
  const { pushToast } = useToast();
  const active = useWorkspaceStore((s) => s.workspaces.find((w) => w.id === workspaceId));
  const shared = useWorkspaceStore((s) => s.workspaces.find((w) => w.key_mode === "shared_master" && !w.is_locked));
  const tree = useWorkspaceStore((s) => s.pageTree);
  const [title, setTitle] = useState("");
  const [sourceId, setSourceId] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [busy, setBusy] = useState(false);
  const [visits, setVisits] = useState<Visit[]>([]);
  const [error, setError] = useState("");
  const privateSpace = active?.key_mode === "independent_password";

  useEffect(() => {
    let live = true;
    if (privateSpace && !active?.is_locked) {
      void safeInvoke<Visit[]>("private_access_history", { workspaceId, clear: false })
        .then((result) => { if (live) setVisits(result); })
        .catch((err) => { if (live) setError(formatAppError(err)); });
    }
    return () => { live = false; };
  }, [workspaceId, privateSpace, active?.is_locked]);

  if (!active || active.is_locked) return null;

  const create = async (folder: boolean, migrate = false) => {
    const source = migrate ? tree.find(p => p.id === sourceId && !p.is_node_locked && !p.is_deleted) : null;
    if (migrate && (!source || privateSpace)) return;
    if (!privateSpace && (!validPassword(password) || password !== confirm)) {
      setError(password === confirm ? passwordRule : "两次密码不一致");
      return;
    }
    if (source && !window.confirm("将「" + source.title + "」及子页面移到新的独立密码空间？原件会进入原空间回收站，已有备份和原空间历史仍可读取。")) return;
    setBusy(true);
    setError("");
    try {
      await flushAllEditors(true);
      const store = useWorkspaceStore.getState();
      if (store.activeWorkspaceId !== workspaceId) return;
      const ws = privateSpace ? active : await store.createWorkspace({
        name: title.trim(), icon: "🔐", independent_password: password,
      });
      if (useWorkspaceStore.getState().activeWorkspaceId !== ws.id) return;
      useTabsStore.getState().resetForWorkspace(ws.id);
      const page = source ? await movePageCrossWorkspace({
        source_workspace_id: workspaceId, target_workspace_id: ws.id, page_id: source.id, copy_only: false,
      }) : await store.createPage({
        workspace_id: ws.id, title: title.trim(), node_type: folder ? "folder" : "document",
        icon: folder ? "📁" : "🔒",
      });
      if (source) await store.loadPageTree(ws.id);
      if (useWorkspaceStore.getState().activeWorkspaceId !== ws.id) return;
      useTabsStore.getState().openPage({ workspaceId: ws.id, pageId: page.id, title: page.title, icon: page.icon });
      useUiStore.getState().setSettingsOpen(false);
    } catch (err) {
      pushToast({ title: source ? "迁入失败，请检查原空间和新空间" : "创建私密内容失败", description: formatAppError(err), variant: "error" });
    } finally {
      setBusy(false);
    }
  };

  const leave = async () => {
    if (!shared) return;
    setBusy(true);
    try {
      await flushAllEditors(true);
      await useWorkspaceStore.getState().switchWorkspace(shared.id);
      if (useWorkspaceStore.getState().activeWorkspaceId !== shared.id) return;
      useTabsStore.getState().resetForWorkspace(shared.id);
      useUiStore.getState().setSettingsOpen(false);
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <details className="space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
      <summary className="cursor-pointer text-sm font-semibold">
        <LockKeyhole size={15} className="mr-1 inline" /> 私密页面与文件夹{privateSpace && " · 访问记录"}
      </summary>
      <p className="text-xs leading-relaxed text-[var(--cn-text-secondary)]">
        {privateSpace
          ? "新内容使用当前空间的独立密码。切换到其他空间或锁定应用后，返回时需要重新输入密码。"
          : "将新建一个独立密码工作空间，首个页面或文件夹和空间同名。该空间内的笔记与附件共用此密码。请妥善保管独立密码。"}
      </p>
      <Input label="名称" value={title} onChange={(e) => setTitle(e.target.value)} disabled={busy} />
      {!privateSpace && (
        <div className="grid gap-2 sm:grid-cols-2">
          <Input label="独立密码" type="password" autoComplete="new-password" disabled={busy}
            value={password} onChange={(e) => setPassword(e.target.value)} />
          <Input label="再次输入" type="password" autoComplete="new-password" disabled={busy}
            value={confirm} onChange={(e) => setConfirm(e.target.value)} />
        </div>
      )}
      {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
      <div className="flex flex-wrap gap-2">
        <Button size="sm" disabled={busy || !title.trim()} onClick={() => void create(false)}>新建私密页面</Button>
        <Button size="sm" variant="secondary" disabled={busy || !title.trim()} onClick={() => void create(true)}>新建私密文件夹</Button>
        {privateSpace && shared && <Button size="sm" variant="secondary" disabled={busy} onClick={() => void leave()}>锁定并离开</Button>}
      </div>
      {!privateSpace && <div className="space-y-2 border-t border-[var(--cn-border)] pt-2">
        <div className="flex flex-wrap items-center gap-2">
          <select className="min-w-0 max-w-full flex-1 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-1.5 text-xs"
            aria-label="原空间的页面或文件夹" value={sourceId} onChange={e => setSourceId(e.target.value)}>
            <option value="">迁入已有页面或文件夹</option>
            {tree.filter(p => !p.is_deleted && !p.is_node_locked).map(p => <option key={p.id} value={p.id}>{p.title}</option>)}
          </select>
          <Button size="sm" variant="secondary" disabled={busy || !title.trim() || !sourceId}
            onClick={() => void create(false, true)}>新建私密空间并迁入</Button>
        </div>
        <p className="text-xs text-[var(--cn-text-muted)]">上方名称和密码用于新空间。迁入会重新加密当前内容及附件。原件进入原空间回收站，历史和旧备份继续由原密码保护。</p>
      </div>}
      {privateSpace && (
        <>
          <div className="flex items-center justify-between gap-2 text-xs">
            最近 100 条成功解锁和页面打开记录，仅保留在当前空间
            <Button variant="ghost" size="sm" disabled={!visits.length || busy}
              onClick={() => void safeInvoke<Visit[]>("private_access_history", { workspaceId, clear: true })
                .then(setVisits).catch((err) => setError(formatAppError(err)))}>清空记录</Button>
          </div>
          <ul className="max-h-32 space-y-1 overflow-auto text-xs text-[var(--cn-text-secondary)]">
            {visits.map(([time, id], index) => (
              <li key={index} className="truncate">{formatDateTime(time)}　{id
                ? tree.find((page) => page.id === id)?.title || "已移除的页面" : "解锁工作空间"}</li>
            ))}
          </ul>
        </>
      )}
    </details>
  );
}
