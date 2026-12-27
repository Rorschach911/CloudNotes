import React, { useMemo, useState } from "react";
import type { PageNode, WorkspaceSummary } from "@cloudnotes/shared-types";
import type { EditorAction } from "@cloudnotes/editor";
import { Button, IconButton, Popover, useToast } from "@cloudnotes/ui";
import { ArrowUpRight, CheckSquare, ChevronRight, FolderOpen, HardDrive, LayoutGrid, Library, Plus, RefreshCw, Settings2, Zap } from "lucide-react";
import { formatAppError } from "@/lib/ipc";
import { formatRelativeTime } from "@/lib/format";
import { createTemplateNote, templates, updatePreferences, type Preferences } from "@/lib/workbench";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { useWorkbench } from "./WorkbenchProvider";
import { Tasks } from "./Tasks";

const tabs = [
  ["home", "概览", LayoutGrid],
  ["tasks", "任务中心", CheckSquare],
  ["templates", "模板库", Library],
  ["preferences", "偏好", Settings2],
] as const;
const shortcutLabels: Record<EditorAction, string> = {
  todo: "切换待办", heading: "切换二级标题", duplicate: "复制选中块", up: "上移选中块", down: "下移选中块",
};
const card = "rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-4";
const item = "flex w-full items-center gap-2 rounded-lg px-2 py-2 text-left text-sm hover:bg-[var(--cn-bg-hover)]";

function PreferencesForm({ value, workspaceId }: { value: Preferences; workspaceId: string }) {
  const [prefs, setPrefs] = useState(value);
  const [saving, setSaving] = useState(false);
  const { refresh } = useWorkbench();
  const { pushToast } = useToast();
  const save = async () => {
    setSaving(true);
    try {
      await updatePreferences(workspaceId, prefs);
      await refresh();
      pushToast({ title: "工作台偏好已保存", variant: "success" });
    } catch (err) {
      pushToast({ title: "保存偏好失败", description: formatAppError(err), variant: "error" });
    } finally { setSaving(false); }
  };
  return <div className="max-w-xl space-y-4 text-sm">
    <h3 className="font-semibold">自动创建</h3>
    {(["daily", "weekly"] as const).map(period => (
      <label key={period} className="flex items-center gap-2">
        <input type="checkbox" checked={prefs[period]}
          onChange={e => setPrefs({ ...prefs, [period]: e.target.checked })} />
        {period === "daily" ? "每天创建日记" : "每周创建周报"}
      </label>
    ))}
    <p className="text-xs text-[var(--cn-text-muted)]">按本机日期，在当前工作区解锁时创建。每周从周一开始。</p>
    <h3 className="border-t border-[var(--cn-border)] pt-4 font-semibold">编辑器快捷键</h3>
    {(Object.keys(shortcutLabels) as EditorAction[]).map(action => (
      <label key={action} className="flex items-center gap-2">
        <span className="flex-1">{shortcutLabels[action]}</span>
        <span className="text-xs text-[var(--cn-text-muted)]">Alt + Shift +</span>
        <select aria-label={shortcutLabels[action]} className="rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-app)] px-2 py-1 text-xs"
          value={prefs.shortcuts[action] ?? ""}
          onChange={e => {
            const shortcuts = { ...prefs.shortcuts };
            if (e.target.value) shortcuts[action] = e.target.value;
            else delete shortcuts[action];
            setPrefs({ ...prefs, shortcuts });
          }}>
          <option value="">未分配</option>
          {Array.from("ABCDEFGHIJKLMNOPQRSTUVWXYZ", key => (
            <option key={key} value={key} disabled={Object.values(prefs.shortcuts).includes(key) && prefs.shortcuts[action] !== key}>{key}</option>
          ))}
        </select>
      </label>
    ))}
    <Button size="sm" variant="primary" loading={saving} onClick={() => void save()}>保存偏好</Button>
  </div>;
}

interface Props {
  workspace: WorkspaceSummary;
  create: (type: "document" | "folder") => Promise<void>;
  database: () => Promise<void>;
}

export function Workbench({ workspace, create, database }: Props) {
  const { pushToast } = useToast();
  const [tab, setTab] = useState<typeof tabs[number][0]>("home");
  const [list, setList] = useState<"最近编辑" | "最近访问" | "收藏">("最近编辑");
  const [creating, setCreating] = useState(false);
  const { data, refresh, error } = useWorkbench();
  const tree = useWorkspaceStore(s => s.pageTree);
  const createPage = useWorkspaceStore(s => s.createPage);
  const loadPageTree = useWorkspaceStore(s => s.loadPageTree);
  const openPage = useTabsStore(s => s.openPage);
  const recentPageIds = useTabsStore(s => s.recentPageIds);
  const pages = useMemo(() => tree.filter(p => !p.is_deleted && !p.is_node_locked), [tree]);
  const custom = pages.filter(p => p.is_template && p.node_type === "document");
  const byId = new Map(pages.map(p => [p.id, p]));
  const recent = [...new Set([...recentPageIds, ...(data?.recent ?? [])])].map(id => byId.get(id)).filter((p): p is PageNode => !!p);
  const sorted = [...pages].sort((a, b) => b.updated_at - a.updated_at);
  const entries = list === "最近编辑" ? sorted.filter(p => p.node_type !== "folder") :
    list === "收藏" ? sorted.filter(p => p.is_favorite) : recent;
  const open = (page: PageNode) => {
    if (workspace.id === useWorkspaceStore.getState().activeWorkspaceId) {
      openPage({ workspaceId: workspace.id, pageId: page.id, title: page.title, icon: page.icon });
    }
  };

  const useTemplate = async (template: keyof typeof templates | PageNode) => {
    if (creating) return;
    setCreating(true);
    try {
      const page = typeof template === "string"
        ? await createTemplateNote(workspace.id, template)
        : await createPage({ workspace_id: workspace.id, node_type: "document", template_id: template.id,
            title: template.title + " · 副本", icon: template.icon });
      if (page && useWorkspaceStore.getState().activeWorkspaceId === workspace.id) {
        if (!byId.has(page.id)) await loadPageTree(workspace.id);
        open(page);
      }
    } catch (err) {
      pushToast({ title: "创建笔记失败", description: formatAppError(err), variant: "error" });
    } finally { setCreating(false); }
  };

  return <div className="h-full overflow-y-auto bg-[var(--cn-bg-app)] text-[var(--cn-text-primary)]">
    <div className="mx-auto max-w-5xl px-4 py-6 sm:px-7 sm:py-9">
      <header className="mb-5 flex flex-wrap items-end justify-between gap-4">
        <div className="min-w-0">
          <div className="mb-1 truncate text-xs text-[var(--cn-text-muted)]">
            {workspace.name} · {new Date().toLocaleDateString("zh-CN", { month: "long", day: "numeric", weekday: "long" })}
          </div>
          <h1 className="text-2xl font-semibold tracking-tight">工作台</h1>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="ghost" leftIcon={<HardDrive size={15} />}
            onClick={() => useUiStore.getState().openSettings("port")}>数据管理</Button>
          <Button size="sm" variant="ghost" leftIcon={<FolderOpen size={15} />}
            onClick={() => useUiStore.getState().setLibraryOpen(true)}>资料管理</Button>
          <Button size="sm" variant="secondary" leftIcon={<Zap size={15} />}
            onClick={() => useUiStore.getState().setQuickCaptureOpen(true)}>速记</Button>
          <Popover placement="bottom-end" trigger={<Button variant="primary" size="sm" leftIcon={<Plus size={15} />}>新建</Button>}
            content={close => <div className="w-36 p-1">
              <button type="button" className={item} onClick={() => { close(); void create("document"); }}>空白文档</button>
              <button type="button" className={item} onClick={() => { close(); void create("folder"); }}>文件夹</button>
              <button type="button" className={item} onClick={() => { close(); void database(); }}>多维表</button>
              <button type="button" className={item} onClick={() => { close(); setTab("templates"); }}>从模板创建</button>
            </div>} />
        </div>
      </header>

      <nav className="mb-5 flex items-center gap-1 overflow-x-auto border-b border-[var(--cn-border)]">
        {tabs.map(([id, label, Icon]) => <button key={id} type="button" onClick={() => setTab(id)}
          aria-current={id === tab ? "page" : undefined}
          className={`flex shrink-0 items-center gap-1.5 border-b-2 px-2 py-2.5 text-sm ${id === tab
            ? "border-[var(--cn-accent)] font-medium text-[var(--cn-accent)]"
            : "border-transparent text-[var(--cn-text-secondary)] hover:text-[var(--cn-text-primary)]"}`}>
          <Icon size={14} className="hidden sm:block" />{label}
        </button>)}
        <div className="ml-auto">
          <IconButton label="刷新工作台" size="sm" onClick={() => void refresh()}><RefreshCw size={14} /></IconButton>
        </div>
      </nav>
      {error && <div className="mb-4 text-sm text-[var(--cn-danger)]" role="alert">工作台加载失败 · {error}</div>}

      {tab === "home" && <>
        <div className="mb-4 flex flex-wrap gap-2">
          {(["daily", "weekly"] as const).map(id => <Button key={id} size="sm" variant="secondary" disabled={creating}
            onClick={() => void useTemplate(id)}>{templates[id][0]} {id === "daily" ? "今天的日记" : "本周周报"}</Button>)}
          <Button size="sm" variant="ghost" onClick={() => useUiStore.getState().setCommandPaletteOpen(true)}>搜索笔记</Button>
        </div>
        <div className="grid gap-4 [grid-template-columns:repeat(auto-fit,minmax(min(100%,320px),1fr))]">
          <section className={card + " min-w-0"}>
            <div className="mb-3 flex items-center gap-1">
              {(["最近编辑", "最近访问", "收藏"] as const).map(label => (
                <button key={label} type="button" onClick={() => setList(label)} aria-pressed={list === label}
                  className={`rounded-md px-2 py-1 text-sm ${list === label ? "bg-[var(--cn-accent-soft)] font-medium text-[var(--cn-accent)]" : "text-[var(--cn-text-muted)]"}`}>{label}</button>
              ))}
            </div>
            {!entries.length && <p className="py-8 text-center text-xs text-[var(--cn-text-muted)]">暂无{list}的页面</p>}
            {entries.slice(0, 10).map(p => <button type="button" key={p.id} className={item} onClick={() => open(p)}>
              <span>{p.icon || "📄"}</span><span className="min-w-0 flex-1 truncate">{p.title || "无标题文档"}</span>
              {list === "最近编辑" && <span className="text-xs text-[var(--cn-text-muted)]">{formatRelativeTime(p.updated_at)}</span>}
            </button>)}
          </section>
          <section className={card + " min-w-0"}>
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-sm font-semibold">今日待办与逾期</h2>
              <button className="flex items-center gap-1 text-xs text-[var(--cn-accent)]" type="button" onClick={() => setTab("tasks")}>
                全部任务<ChevronRight size={14} />
              </button>
            </div>
            {data && <Tasks compact workspaceId={workspace.id} />}
          </section>
        </div>
      </>}
      {tab === "tasks" && data && <Tasks workspaceId={workspace.id} />}
      {tab === "templates" && <>
        <div className="grid gap-3 [grid-template-columns:repeat(auto-fit,minmax(min(100%,210px),1fr))]">
          {(Object.keys(templates) as (keyof typeof templates)[]).map(id => {
            const [icon, label, description] = templates[id];
            return <button type="button" className={card + " text-left hover:border-[var(--cn-accent)]"} key={id}
              disabled={creating} onClick={() => void useTemplate(id)}>
              <span className="mb-2 flex items-center gap-2 text-sm font-semibold">{icon} {label}<ArrowUpRight className="ml-auto" size={14} /></span>
              <span className="text-xs text-[var(--cn-text-muted)]">{description}</span>
            </button>;
          })}
        </div>
        <h3 className="mb-2 mt-6 text-sm font-semibold">我的模板</h3>
        <p className="mb-2 text-xs text-[var(--cn-text-muted)]">在文档树中打开页面菜单，选择“设为模板”。在这里点击模板即可创建副本。</p>
        {custom.map(t => <button type="button" className={item} key={t.id} disabled={creating} onClick={() => void useTemplate(t)}>{t.icon || "📄"} {t.title}</button>)}
      </>}
      {tab === "preferences" && data && <PreferencesForm workspaceId={workspace.id} value={data.preferences} />}
      {!data && !error && <p className="py-5 text-center text-sm text-[var(--cn-text-muted)]" role="status">正在读取加密工作区…</p>}
    </div>
  </div>;
}
