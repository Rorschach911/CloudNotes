import type { BacklinkItem, BlockRecord, PageSnapshotMeta } from "@cloudnotes/shared-types";
import { Badge, Button, IconButton, Modal, Tabs, useToast } from "@cloudnotes/ui";
import { BlockDiff } from "@/features/document/BlockConflictDialog";
import { PageTimes } from "@/features/workspace/PageTimes";
import { snapshotChanges } from "@/features/document/blockComparison";
import {
  Camera,
  History,
  Info,
  Link2,
  ListTree,
  Loader2,
  RotateCcw,
  X,
} from "lucide-react";
import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  emitPageBlocksSynced,
  flushAllEditors,
  focusBlockInPane,
} from "@/lib/editorRegistry";
import { formatDateTime } from "@/lib/format";
import {
  createPageSnapshot,
  createSnapshotCopy,
  getPageBlocks,
  getSnapshotBlocks,
  formatAppError,
  parseAppError,
  getBacklinks,
  listPageSnapshots,
  restorePageSnapshot,
} from "@/lib/ipc";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore, type InspectorTab } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export interface RightInspectorProps {
  onClose?: () => void;
  className?: string;
}

export function RightInspector(props: RightInspectorProps) {
  const workspace = useWorkspaceStore(s => s.activeWorkspaceId);
  const page = useTabsStore(s => s.activePane === "right" && s.splitPageId
    ? s.splitPageId : s.tabs.find(t => t.id === s.activeTabId)?.pageId);
  return <PageInspector key={JSON.stringify([workspace, page])} {...props} />;
}

const reasons: Record<string, string> = {
  auto: "自动快照", before_restore: "恢复前的版本", manual: "手动快照", conflict_backup: "合并前的版本",
};

function PageInspector({ onClose, className = "" }: RightInspectorProps) {
  const { pushToast } = useToast();

  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const pageTree = useWorkspaceStore((s) => s.pageTree);

  const tabs = useTabsStore((s) => s.tabs);
  const activeTabId = useTabsStore((s) => s.activeTabId);
  const splitPageId = useTabsStore((s) => s.splitPageId);
  const activePane = useTabsStore((s) => s.activePane);
  const openPage = useTabsStore((s) => s.openPage);

  const inspectorTab = useUiStore((s) => s.inspectorTab);
  const setInspectorTab = useUiStore((s) => s.setInspectorTab);
  const activeTocHeadings = useUiStore((s) => s.activeTocHeadings);
  const activeWordStats = useUiStore((s) => s.activeWordStats);

  const activePageId = useMemo(() => {
    if (activePane === "right" && splitPageId) return splitPageId;
    return tabs.find((t) => t.id === activeTabId)?.pageId ?? null;
  }, [activePane, splitPageId, tabs, activeTabId]);

  const activePageNode = useMemo(
    () => (activePageId ? pageTree.find((n) => n.id === activePageId) ?? null : null),
    [pageTree, activePageId],
  );

  const [backlinks, setBacklinks] = useState<BacklinkItem[]>([]);
  const [loadingBacklinks, setLoadingBacklinks] = useState(false);

  const [snapshots, setSnapshots] = useState<PageSnapshotMeta[]>([]);
  const [loadingSnapshots, setLoadingSnapshots] = useState(false);
  const [creatingSnapshot, setCreatingSnapshot] = useState(false);
  const [restoringId, setRestoringId] = useState<string | null>(null);
  const [preview, setPreview] = useState<{ meta: PageSnapshotMeta; current: BlockRecord[]; saved: BlockRecord[] } | null>(null);
  const changes = useMemo(() => preview ? snapshotChanges(preview.current, preview.saved) : [], [preview]);
  const [historyError, setHistoryError] = useState("");
  const active = React.useRef(true);
  useEffect(() => {
    active.current = true;
    return () => { active.current = false; };
  }, []);

  const loadBacklinks = useCallback(async () => {
    if (!activeWorkspaceId || !activePageId) {
      setBacklinks([]);
      return;
    }
    setLoadingBacklinks(true);
    try {
      const list = await getBacklinks(activeWorkspaceId, activePageId);
      setBacklinks(list);
    } catch {
      setBacklinks([]);
    } finally {
      setLoadingBacklinks(false);
    }
  }, [activeWorkspaceId, activePageId]);

  const loadSnapshots = useCallback(async () => {
    if (!activeWorkspaceId || !activePageId) {
      setSnapshots([]);
      return;
    }
    setLoadingSnapshots(true);
    setHistoryError("");
    try {
      const list = await listPageSnapshots(activeWorkspaceId, activePageId);
      setSnapshots(list);
    } catch (err) {
      setHistoryError(formatAppError(err));
      setSnapshots([]);
    } finally {
      setLoadingSnapshots(false);
    }
  }, [activeWorkspaceId, activePageId]);

  useEffect(() => {
    if (inspectorTab === "backlinks") {
      void loadBacklinks();
    } else if (inspectorTab === "info") {
      void loadSnapshots();
    }
  }, [inspectorTab, loadBacklinks, loadSnapshots]);

  const handleCreateSnapshot = async () => {
    if (!activeWorkspaceId || !activePageId) return;
    setCreatingSnapshot(true);
    try {
      await flushAllEditors(true);
      await createPageSnapshot(activeWorkspaceId, activePageId, "手动快照");
      pushToast({ title: "已创建页面历史快照", variant: "success" });
      await loadSnapshots();
    } catch (err) {
      pushToast({ title: "创建快照失败", description: formatAppError(err), variant: "error" });
    } finally {
      setCreatingSnapshot(false);
    }
  };

  const compare = async (meta: PageSnapshotMeta) => {
    if (!activeWorkspaceId || !activePageId || restoringId) return;
    setRestoringId(meta.id);
    try {
      await flushAllEditors(true);
      const [current, saved] = await Promise.all([
        getPageBlocks(activeWorkspaceId, activePageId),
        getSnapshotBlocks(activeWorkspaceId, activePageId, meta.id),
      ]);
      setPreview({ meta, current: current.blocks, saved });
    } catch (err) {
      pushToast({ title: "无法比较版本", description: formatAppError(err), variant: "error" });
    } finally {
      setRestoringId(null);
    }
  };

  const restoreCopy = async (meta: PageSnapshotMeta) => {
    if (!activeWorkspaceId || !activePageId || restoringId) return;
    setRestoringId(meta.id);
    try {
      const page = await createSnapshotCopy(activeWorkspaceId, activePageId, meta.id);
      await useWorkspaceStore.getState().loadPageTree(activeWorkspaceId);
      if (!active.current) return;
      setPreview(null);
      openPage({ workspaceId: activeWorkspaceId, pageId: page.id, title: page.title, icon: page.icon });
    } catch (err) {
      pushToast({ title: "创建副本失败", description: formatAppError(err), variant: "error" });
    } finally {
      setRestoringId(null);
    }
  };

  const handleRestoreSnapshot = async () => {
    if (!activeWorkspaceId || !activePageId || !preview || restoringId) return;
    const snapshot = preview.meta;
    setRestoringId(snapshot.id);
    try {
      await flushAllEditors(true);
      if (!active.current || snapshot.page_id !== activePageId) return;
      const res = await restorePageSnapshot(activeWorkspaceId, activePageId, snapshot.id, preview.current);
      setPreview(null);
      emitPageBlocksSynced({
        workspace_id: activeWorkspaceId,
        page_id: activePageId,
        hlc: res.hlc,
        updated_block_ids: res.blocks.map((b) => b.id),
        source: "snapshot_restore",
      });
      pushToast({ title: "已恢复历史快照，可从恢复前的版本撤销", variant: "success" });
      await loadSnapshots();
    } catch (err) {
      if (parseAppError(err)?.code === "BlockConflict") {
        setPreview(null);
        pushToast({ title: "页面有新修改，已取消恢复", description: "请重新对比后再确认。", variant: "error" });
        return;
      }
      pushToast({ title: "恢复快照失败", description: formatAppError(err), variant: "error" });
    } finally {
      setRestoringId(null);
    }
  };

  return (
    <aside
      className={`flex h-full flex-col overflow-hidden border-l border-[var(--cn-border)] bg-[var(--cn-bg-sidebar)] ${className}`}
    >
      <div className="flex shrink-0 items-center justify-between border-b border-[var(--cn-border)] px-3 py-2">
        <span className="text-xs font-semibold text-[var(--cn-text-primary)]">页面检查器</span>
        {onClose && (
          <IconButton label="关闭检查器" size="xs" onClick={onClose}>
            <X size={14} />
          </IconButton>
        )}
      </div>

      <div className="shrink-0 px-2 pt-2">
        <Tabs
          variant="pills"
          activeKey={inspectorTab}
          onChange={(k) => setInspectorTab(k as InspectorTab)}
          items={[
            { key: "toc", label: "目录", icon: <ListTree size={13} /> },
            {
              key: "backlinks",
              label: "反链",
              icon: <Link2 size={13} />,
              badge:
                backlinks.length > 0 ? (
                  <Badge variant="accent" size="sm">
                    {backlinks.length}
                  </Badge>
                ) : undefined,
            },
            { key: "info", label: "信息", icon: <Info size={13} /> },
          ]}
        />
      </div>

      <div className="flex-1 overflow-y-auto p-3">
        {!activePageId ? (
          <div className="py-12 text-center text-xs text-[var(--cn-text-muted)]">
            打开任意文档后查看目录、反向链接与快照
          </div>
        ) : inspectorTab === "toc" ? (
          activeTocHeadings.length === 0 ? (
            <div className="py-10 text-center text-xs text-[var(--cn-text-muted)]">
              当前文档暂无 H1–H3 标题
            </div>
          ) : (
            <nav className="space-y-1">
              {activeTocHeadings.map((h) => (
                <button
                  key={h.blockId}
                  type="button"
                  onClick={() => focusBlockInPane(activePageId, h.blockId, activePane)}
                  style={{ paddingLeft: `${8 + (h.level - 1) * 14}px` }}
                  className="block w-full truncate rounded-md py-1.5 pr-2 text-left text-xs text-[var(--cn-text-secondary)] transition-colors hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
                >
                  {h.text || "(空标题)"}
                </button>
              ))}
            </nav>
          )
        ) : inspectorTab === "backlinks" ? (
          loadingBacklinks ? (
            <div className="flex items-center justify-center gap-2 py-10 text-xs text-[var(--cn-text-muted)]">
              <Loader2 size={14} className="animate-spin" /> 检索反向链接...
            </div>
          ) : backlinks.length === 0 ? (
            <div className="py-10 text-center text-xs text-[var(--cn-text-muted)]">
              暂无其他页面引用此文档
            </div>
          ) : (
            <div className="space-y-2">
              {backlinks.map((item, idx) => (
                <button
                  key={`${item.source_page_id}-${item.source_block_id}-${idx}`}
                  type="button"
                  onClick={() => {
                    if (!activeWorkspaceId) return;
                    openPage({
                      workspaceId: activeWorkspaceId,
                      pageId: item.source_page_id,
                      title: item.source_page_title,
                      icon: item.source_page_icon,
                      blockId: item.source_block_id,
                    });
                  }}
                  className="w-full rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-2.5 text-left transition-colors hover:border-[var(--cn-accent)]"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="flex min-w-0 items-center gap-1.5 text-xs font-semibold text-[var(--cn-text-primary)]">
                      <span>{item.source_page_icon || "📄"}</span>
                      <span className="truncate">{item.source_page_title}</span>
                    </span>
                    <Badge variant="default" size="sm">
                      {item.link_type === "block_ref"
                        ? "块引用"
                        : item.link_type === "synced_block"
                          ? "同步块"
                          : "双链"}
                    </Badge>
                  </div>
                  {item.snippet && (
                    <p className="mt-1.5 line-clamp-2 text-[11.5px] leading-relaxed text-[var(--cn-text-secondary)]">
                      {item.snippet}
                    </p>
                  )}
                </button>
              ))}
            </div>
          )
        ) : (
          <div className="space-y-4">
            {/* Word & Block Stats */}
            <div className="grid grid-cols-3 gap-2">
              <div className="rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-2.5 text-center">
                <div className="font-mono text-base font-bold text-[var(--cn-text-primary)]">
                  {activeWordStats.words}
                </div>
                <div className="text-[11px] text-[var(--cn-text-muted)]">字数</div>
              </div>
              <div className="rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-2.5 text-center">
                <div className="font-mono text-base font-bold text-[var(--cn-text-primary)]">
                  {activeWordStats.chars}
                </div>
                <div className="text-[11px] text-[var(--cn-text-muted)]">字符</div>
              </div>
              <div className="rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-2.5 text-center">
                <div className="font-mono text-base font-bold text-[var(--cn-text-primary)]">
                  {activeWordStats.blocks}
                </div>
                <div className="text-[11px] text-[var(--cn-text-muted)]">块数</div>
              </div>
            </div>

            {activePageNode && (
              <div className="rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-2.5 text-xs text-[var(--cn-text-secondary)]">
                <PageTimes page={activePageNode} />
                <div className="mt-1 font-mono text-[11px] text-[var(--cn-text-muted)]">
                  ID: {activePageNode.id.slice(0, 14)}…
                </div>
              </div>
            )}

            {/* Zstd Encrypted Snapshots */}
            <div>
              <div className="mb-2 flex items-center justify-between">
                <span className="flex items-center gap-1.5 text-xs font-semibold text-[var(--cn-text-primary)]">
                  <History size={14} /> 历史版本
                </span>
                <Button
                  variant="secondary"
                  size="sm"
                  loading={creatingSnapshot}
                  leftIcon={<Camera size={12} />}
                  onClick={() => void handleCreateSnapshot()}
                >
                  新建
                </Button>
              </div>

              {historyError && <p role="alert" className="text-xs text-[var(--cn-danger)]">{historyError}</p>}
              {loadingSnapshots ? (
                <div className="flex items-center justify-center gap-2 py-6 text-xs text-[var(--cn-text-muted)]">
                  <Loader2 size={14} className="animate-spin" /> 加载快照列表...
                </div>
              ) : snapshots.length === 0 ? (
                <div className="rounded-lg border border-dashed border-[var(--cn-border)] py-6 text-center text-xs text-[var(--cn-text-muted)]">
                  暂无历史快照
                </div>
              ) : (
                <div className="space-y-2">
                  {snapshots.map((snap) => (
                    <div
                      key={snap.id}
                      className="rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-2.5"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-xs font-medium text-[var(--cn-text-primary)]">
                          {reasons[snap.snapshot_reason] || snap.snapshot_reason || "自动快照"}
                        </span>
                        <Badge variant="default" size="sm">
                          {snap.block_count} 块
                        </Badge>
                      </div>
                      <div className="mt-1.5 flex flex-wrap items-center justify-between">
                        <span className="text-[11px] text-[var(--cn-text-muted)]">
                          {formatDateTime(snap.created_at)}
                        </span>
                        <Button
                          variant="ghost"
                          size="sm"
                          disabled={!!restoringId}
                          loading={restoringId === snap.id}
                          leftIcon={<RotateCcw size={12} />}
                          onClick={() => void compare(snap)}
                        >
                          {snap.snapshot_reason === "before_restore" && snapshots[0] === snap ? "对比并撤销恢复" : "对比与恢复"}
                        </Button>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}
      </div>
      {preview && <Modal open title={"对比历史版本 · " + formatDateTime(preview.meta.created_at)}
        size="lg" onClose={() => { if (!restoringId) setPreview(null); }}
        footer={<>
          <Button variant="secondary" disabled={!!restoringId} onClick={() => void restoreCopy(preview.meta)}>恢复为副本</Button>
          <Button variant="primary" disabled={!!restoringId || !changes.length} onClick={() => void handleRestoreSnapshot()}>恢复此版本</Button>
        </>}>
        <div className="space-y-3">
          <p className="text-sm">{changes.length ? "恢复后会更改 " + changes.length + " 个块。系统会自动保留恢复前的版本，方便撤销。" : "当前内容与快照相同。"}</p>
          {changes.map(m => <BlockDiff key={m.id} change={m} current={preview.current.find(b => b.id === m.id)} incoming="历史版本" />)}
        </div>
      </Modal>}
    </aside>
  );
}
