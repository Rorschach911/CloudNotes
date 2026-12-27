import React, { useEffect, useMemo, useState } from "react";
import { Badge, Button, Modal, useToast } from "@cloudnotes/ui";
import type { AttachmentMeta, PageNode } from "@cloudnotes/shared-types";
import { open } from "@tauri-apps/plugin-dialog";
import { formatBytes, formatRelativeTime } from "@/lib/format";
import { flushAllEditors } from "@/lib/editorRegistry";
import { changePageTag, exportMarkdown, formatAppError, isTauriRuntime, movePage, movePageCrossWorkspace,
  safeInvoke, trashPage } from "@/lib/ipc";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { useUiStore } from "@/stores/uiStore";
import { useTabsStore } from "@/stores/tabsStore";
import { SecureMediaPreviewModal } from "@/features/media/SecureMediaPreviewModal";
import { selectionTree, summarizeFiles, type LibraryIndex } from "./library";
import { KnowledgeView } from "./KnowledgeView";

const tabs = ["整理笔记", "标签", "附件", "知识网络"] as const;
const field = "rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 py-1.5 text-xs min-w-0 max-w-full";
const line = "flex items-center gap-2 py-2 border-b border-[var(--cn-border)] text-sm";
const muted = "text-xs text-[var(--cn-text-muted)]";

export function LibraryModal() {
  const workspaceId = useWorkspaceStore(s => s.activeWorkspaceId);
  const visible = useUiStore(s => s.libraryOpen);
  return visible && workspaceId ? <Library key={workspaceId} ws={workspaceId} /> : null;
}

function Library({ ws }: { ws: string }) {
  const { pushToast } = useToast();
  const store = useWorkspaceStore();
  const setOpen = useUiStore(s => s.setLibraryOpen);
  const [tab, setTab] = useState<typeof tabs[number]>(tabs[0]);
  const [index, setIndex] = useState<LibraryIndex | null>(null);
  const [error, setError] = useState("");
  const [filter, setFilter] = useState("");
  const [selection, setSelection] = useState(new Set<string>());
  const [target, setTarget] = useState("");
  const [copyTo, setCopyTo] = useState("");
  const [tag, setTag] = useState("");
  const [filterTag, setFilterTag] = useState("");
  const [tagName, setTagName] = useState("");
  const [tagColor, setTagColor] = useState("#2563eb");
  const [tagId, setTagId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [duplicatesOnly, setDuplicatesOnly] = useState(false);
  const [file, setFile] = useState<AttachmentMeta | null>(null);
  const [refresh, setRefresh] = useState(0);
  const pages = useMemo(() => store.pageTree.filter(p => !p.is_deleted && !p.is_node_locked), [store.pageTree]);
  const byId = useMemo(() => new Map(pages.map(p => [p.id, p])), [pages]);
  const tree = useMemo(() => selectionTree(pages, selection), [pages, selection]);
  const stats = useMemo(() => summarizeFiles(index?.attachments ?? []), [index]);
  const matches = (name: string) => name.toLowerCase().includes(filter.trim().toLowerCase());
  const shown = pages.filter(p => matches(p.title) && (!filterTag || store.pageTagsMap[p.id]?.some(t => t.id === filterTag)));
  useEffect(() => {
    let live = true;
    void safeInvoke<LibraryIndex>("library_index", { workspaceId: ws })
      .then(data => { if (live) setIndex(data); }, e => { if (live) setError(formatAppError(e)); });
    return () => { live = false; };
  }, [ws, refresh]);
  const visit = (page: PageNode, blockId?: string | null) => {
    if (busy) return;
    setOpen(false);
    useTabsStore.getState().openPage({ workspaceId: ws, pageId: page.id, title: page.title, icon: page.icon, blockId });
  };
  const run = async (job: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await job();
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      if (useWorkspaceStore.getState().activeWorkspaceId === ws) {
        await Promise.allSettled([store.loadPageTree(ws), store.loadTags(ws), store.loadTrash(ws)]);
        setRefresh(n => n + 1);
      }
      setBusy(false);
    }
  };
  const batch = async (kind: "move" | "trash" | "copy" | "export" | "tag" | "untag") => {
    const tagging = kind === "tag" || kind === "untag";
    const jobs = tagging ? pages.filter(p => selection.has(p.id)) : tree.roots;
    if (!jobs.length) return;
    if (kind === "trash" && !window.confirm("将选中页面及其子页面共 " + tree.total + " 页移入回收站？")) return;
    if (kind === "move" && target && !tree.targets.some(p => p.id === target)) throw new Error("请选择有效的目标目录。");
    if (kind === "copy" && !store.workspaces.some(w => w.id === copyTo && !w.is_locked && w.id !== ws)) throw new Error("请先解锁目标空间。");
    await flushAllEditors(true);
    let directory = "";
    if (kind === "export" && isTauriRuntime()) {
      const path = await open({ directory: true, multiple: false, title: "选择 Markdown 批量导出目录" });
      if (!path) return;
      directory = path;
    }
    const failures: string[] = [];
    const retry = new Set<string>();
    let previous = pages.filter(p => p.parent_id === (target || null)).map(p => p.order_key).sort().at(-1);
    for (const page of jobs) {
      if (useWorkspaceStore.getState().activeWorkspaceId !== ws) return;
      try {
        switch (kind) {
          case "trash": useTabsStore.getState().removeTabsForPages(await trashPage(ws, page.id)); break;
          case "move": previous = (await movePage({ workspace_id: ws, page_id: page.id,
            new_parent_id: target || null, prev_order_key: previous })).order_key; break;
          case "copy": await movePageCrossWorkspace({ source_workspace_id: ws, target_workspace_id: copyTo,
            page_id: page.id, copy_only: true }); break;
          case "export": await exportMarkdown({ workspace_id: ws, root_page_id: page.id,
            output_dir: directory ? directory + "/CloudNotes-" + page.id.replace(/[^a-zA-Z0-9_-]/g, "") : "", use_wikilinks: true }); break;
          default: await changePageTag(ws, page.id, tag, kind === "tag");
        }
      } catch (err) {
        failures.push(page.title + " · " + formatAppError(err));
        retry.add(page.id);
      }
    }
    setSelection(retry);
    if (failures.length) setError("以下项目未完成，可重新操作。\n" + failures.join("\n"));
    else pushToast({ title: "已处理 " + jobs.length + " 项", variant: "success" });
  };
  const toggle = (id: string) => setSelection(prev => {
    const next = new Set(prev);
    if (next.has(id)) next.delete(id); else next.add(id);
    return next;
  });
  const resetTag = () => { setTagName(""); setTagId(null); setTagColor("#2563eb"); };
  return <>
    <Modal open={!file} size="xl" title="资料管理" onClose={() => { if (!busy) setOpen(false); }}>
      <div className="flex flex-wrap items-center gap-1 pb-3">
        {tabs.map(t => <Button key={t} size="sm" variant={t === tab ? "primary" : "ghost"} disabled={busy}
          onClick={() => { setTab(t); setFilter(""); }}>{t}</Button>)}
        {tab !== "知识网络" && <input className={field + " ml-auto"} value={filter} onChange={e => setFilter(e.target.value)} placeholder="按名称筛选" />}
      </div>
      {error && <p role="alert" className="mb-2 whitespace-pre-wrap text-sm text-[var(--cn-danger)]">{error}</p>}
      {busy && <p role="status" className={muted}>正在处理，请稍候…</p>}
      {tab === "整理笔记" && <>
        <fieldset disabled={busy} className="flex flex-wrap items-center gap-2 rounded-lg bg-[var(--cn-bg-sidebar)] p-3 text-xs">
          <button type="button" onClick={() => setSelection(new Set(shown.map(p => p.id)))}>全选当前 {shown.length} 页</button>
          <button type="button" onClick={() => setSelection(new Set())}>清空已选 {selection.size} 页</button>
          <select className={field} aria-label="按标签筛选" value={filterTag} onChange={e => setFilterTag(e.target.value)}>
            <option value="">全部标签</option>{store.tags.map(t => <option key={t.id} value={t.id}>{t.name}</option>)}
          </select>
          <select className={field} aria-label="选择要更改的标签" value={tag} onChange={e => setTag(e.target.value)}>
            <option value="">批量更改标签</option>{store.tags.map(t => <option key={t.id} value={t.id}>{t.name}</option>)}
          </select>
          {tag && (["tag","untag"] as const).map(k => <Button key={k} size="sm" disabled={!selection.size} onClick={() => void run(() => batch(k))}>
            {k === "tag" ? "添加此标签" : "移除此标签"}</Button>)}
          <div className="flex w-full flex-wrap items-center gap-2">
            <select className={field} aria-label="移动目标" value={target} onChange={e => setTarget(e.target.value)}>
              <option value="">工作区根目录</option>
              {tree.targets.map(p => <option key={p.id} value={p.id}>{p.title}</option>)}
            </select>
            <Button size="sm" disabled={!selection.size} onClick={() => void run(() => batch("move"))}>移动到此处</Button>
            <select className={field} aria-label="复制目标" value={copyTo} onChange={e => setCopyTo(e.target.value)}>
              <option value="">选择其他工作区</option>
              {store.workspaces.filter(w => w.id !== ws && !w.is_locked).map(w => <option key={w.id} value={w.id}>{w.name}</option>)}
            </select>
            <Button size="sm" disabled={!selection.size || !copyTo} onClick={() => void run(() => batch("copy"))}>复制</Button>
            <Button size="sm" disabled={!selection.size} onClick={() => void run(() => batch("export"))}>导出 Markdown</Button>
            <Button size="sm" variant="ghost" disabled={!selection.size} onClick={() => void run(() => batch("trash"))}>移入回收站</Button>
          </div>
          <span className={muted}>移动、复制、导出和移入回收站会包含子页面，共 {tree.total} 页。标签仅用于勾选的页面。</span>
        </fieldset>
        {shown.map(p => <div className={line} key={p.id}>
          <input type="checkbox" disabled={busy} aria-label={p.title} checked={selection.has(p.id)} onChange={() => toggle(p.id)} />
          <button className="min-w-0 flex-1 truncate text-left" onClick={() => visit(p)}>{p.icon} {p.title}</button>
          <span className="max-w-[35%] truncate text-xs">{store.pageTagsMap[p.id]?.map(t => "#" + t.name).join(" ")}</span>
          <span className={muted}>{formatRelativeTime(p.updated_at)}</span>
        </div>)}
      </>}
      {tab === "标签" && <>
        <form className="flex flex-wrap items-center gap-2" onSubmit={e => {
          e.preventDefault();
          void run(async () => { await store.upsertTag(ws, tagName.trim(), tagColor, tagId); resetTag(); });
        }}>
          <input type="color" aria-label="标签颜色" value={tagColor} onChange={e => setTagColor(e.target.value)} />
          <input className={field} placeholder="标签名称" value={tagName} onChange={e => setTagName(e.target.value)} />
          <Button type="submit" size="sm" disabled={busy || !tagName.trim()}>{tagId ? "保存" : "新建标签"}</Button>
          {tagId && <Button type="button" size="sm" variant="ghost" onClick={resetTag}>取消</Button>}
        </form>
        {store.tags.filter(t => matches(t.name)).map(t => <div key={t.id} className={line}>
          <button className="flex-1 text-left" onClick={() => { setFilterTag(t.id); setTag(t.id); setTab("整理笔记"); setFilter(""); }}>
            <span style={{ color: t.color }}>●</span> {t.name} · {pages.filter(p => store.pageTagsMap[p.id]?.some(x => x.id === t.id)).length} 页
          </button>
          <Button size="sm" variant="ghost" onClick={() => { setTagId(t.id); setTagName(t.name); setTagColor(/^#[a-f0-9]{6}$/i.test(t.color) ? t.color : "#2563eb"); }}>编辑</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => {
            if (window.confirm("移除标签「" + t.name + "」和关联？笔记将保留。")) void run(async () => {
              await safeInvoke("delete_tag", { workspaceId: ws, tagId: t.id });
              if (tag === t.id) setTag("");
              if (filterTag === t.id) setFilterTag("");
              if (tagId === t.id) resetTag();
            });
          }}>删除</Button>
        </div>)}
      </>}
      {tab === "附件" && index && <>
        <div className="flex flex-wrap items-center gap-3 rounded-lg bg-[var(--cn-bg-sidebar)] p-3 text-xs">
          <span>{index.attachments.length} 个附件 · 原始大小 {formatBytes(stats.logical)}</span>
          <span>按内容去重后 {formatBytes(stats.unique)}</span>
          <label><input type="checkbox" checked={duplicatesOnly} onChange={e => setDuplicatesOnly(e.target.checked)} /> 仅看重复引用（{stats.duplicates}）</label>
        </div>
        {index.attachments.filter(a => matches(a.original_name) && (!duplicatesOnly || stats.counts.get(a.blob_id)! > 1)).map(a => {
          const page = byId.get(a.page_id);
          return <div key={a.id} className={line}>
            <button className="flex-1 truncate text-left" onClick={() => setFile(a)}>{a.original_name}</button>
            {stats.counts.get(a.blob_id)! > 1 && <Badge size="sm">{stats.counts.get(a.blob_id)} 处</Badge>}
            <span className={muted}>{formatBytes(a.size_bytes)}</span>
            {page && <button className="max-w-[30%] truncate text-xs text-[var(--cn-accent)]" onClick={() => visit(page, a.block_id)}>{page.title}</button>}
          </div>;
        })}
      </>}
      {tab === "知识网络" && index && <KnowledgeView workspaceId={ws} pages={pages} index={index} visit={visit}
        onPosition={(id, point) => setIndex(prev => prev && ({ ...prev, positions: { ...prev.positions, [id]: point } }))} />}
    </Modal>
    {file && <SecureMediaPreviewModal open workspaceId={ws} attachment={file} onClose={() => setFile(null)} />}
  </>;
}
