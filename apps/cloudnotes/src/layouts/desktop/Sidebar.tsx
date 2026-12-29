import type { PageNode } from "@cloudnotes/shared-types";
import { Badge, IconButton, Popover, useToast } from "@cloudnotes/ui";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Columns2,
  Copy,
  Database,
  FilePlus2,
  FolderPlus,
  House,
  LayoutTemplate,
  Lock,
  MoreHorizontal,
  Pencil,
  Plus,
  Search,
  ShieldCheck,
  Sparkles,
  Star,
  Trash2,
} from "lucide-react";
import React, { useMemo, useState } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { LogoutButton } from "@/features/lock/WebSession";
import { OfflineIndicator } from "@/features/connection/OfflineIndicator";
import { createDatabase, formatAppError, isTauriRuntime } from "@/lib/ipc";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export interface SidebarProps {
  onSelectPageAfter?: () => void;
  className?: string;
}

type DropPosition = "before" | "inside" | "after";

export function Sidebar({ onSelectPageAfter, className = "" }: SidebarProps) {
  const { pushToast } = useToast();

  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const pageTree = useWorkspaceStore((s) => s.pageTree);
  const trash = useWorkspaceStore((s) => s.trash);
  const switchWorkspace = useWorkspaceStore((s) => s.switchWorkspace);
  const createPage = useWorkspaceStore((s) => s.createPage);
  const loadPageTree = useWorkspaceStore((s) => s.loadPageTree);
  const movePage = useWorkspaceStore((s) => s.movePage);
  const updatePageMeta = useWorkspaceStore((s) => s.updatePageMeta);
  const trashPage = useWorkspaceStore((s) => s.trashPage);

  const tabs = useTabsStore((s) => s.tabs);
  const activeTabId = useTabsStore((s) => s.activeTabId);
  const openPage = useTabsStore((s) => s.openPage);
  const openInSplit = useTabsStore((s) => s.openInSplit);
  const syncTabMeta = useTabsStore((s) => s.syncTabMeta);
  const removeTabsForPages = useTabsStore((s) => s.removeTabsForPages);
  const resetForWorkspace = useTabsStore((s) => s.resetForWorkspace);

  const setCommandPaletteOpen = useUiStore((s) => s.setCommandPaletteOpen);
  const setQuickCaptureOpen = useUiStore((s) => s.setQuickCaptureOpen);
  const setTrashOpen = useUiStore((s) => s.setTrashOpen);
  const setCreateWorkspaceOpen = useUiStore((s) => s.setCreateWorkspaceOpen);
  const setUnlockWorkspaceModalId = useUiStore((s) => s.setUnlockWorkspaceModalId);

  const [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({});
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [draggedId, setDraggedId] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<{
    id: string;
    position: DropPosition;
  } | null>(null);

  const activeWorkspace = useMemo(
    () => workspaces.find((w) => w.id === activeWorkspaceId) ?? null,
    [workspaces, activeWorkspaceId],
  );

  const activePageId = useMemo(
    () => tabs.find((t) => t.id === activeTabId)?.pageId ?? null,
    [tabs, activeTabId],
  );

  const childrenMap = useMemo(() => {
    const map = new Map<string | null, PageNode[]>();
    for (const node of pageTree) {
      if (node.is_deleted) continue;
      const key = node.parent_id ?? null;
      const list = map.get(key) ?? [];
      list.push(node);
      map.set(key, list);
    }
    for (const list of map.values()) {
      list.sort((a, b) => a.order_key.localeCompare(b.order_key));
    }
    return map;
  }, [pageTree]);

  const favorites = useMemo(
    () => pageTree.filter((n) => !n.is_deleted && n.is_favorite),
    [pageTree],
  );

  const templates = useMemo(
    () => pageTree.filter((n) => !n.is_deleted && n.is_template),
    [pageTree],
  );

  const toggleExpand = (id: string) => {
    setExpandedIds((prev) => ({ ...prev, [id]: !prev[id] }));
  };

  const handleSelectWorkspace = async (workspaceId: string) => {
    const target = workspaces.find((w) => w.id === workspaceId);
    if (!target) return;
    if (target.is_locked) {
      setUnlockWorkspaceModalId(target.id);
      return;
    }
    if (target.id === activeWorkspaceId) return;
    try {
      await switchWorkspace(target.id);
      resetForWorkspace(target.id);
    } catch (err) {
      pushToast({ title: "切换工作空间失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleCreateDatabase = async (parentId: string | null = null) => {
    if (!activeWorkspaceId) return;
    try {
      const created = await createDatabase({
        workspace_id: activeWorkspaceId,
        parent_id: parentId,
        title: "未命名多维表",
        icon: "🗂️",
        is_inline: false,
      });
      await loadPageTree(activeWorkspaceId);
      if (parentId) {
        setExpandedIds((prev) => ({ ...prev, [parentId]: true }));
      }
      if (created.database.page_id) {
        openPage({
          workspaceId: activeWorkspaceId,
          pageId: created.database.page_id,
          title: created.database.title,
          icon: created.database.icon,
        });
      }
      onSelectPageAfter?.();
    } catch (err) {
      pushToast({ title: "新建多维表失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleCreateNode = async (
    nodeType: "document" | "folder",
    parentId: string | null = null,
    templateId: string | null = null,
  ) => {
    if (!activeWorkspaceId) return;
    try {
      const created = await createPage({
        workspace_id: activeWorkspaceId,
        parent_id: parentId,
        node_type: nodeType,
        title: nodeType === "folder" ? "新建文件夹" : templateId ? "来自模板的文档" : "无标题文档",
        icon: nodeType === "folder" ? "📁" : null,
        template_id: templateId,
      });
      if (parentId) {
        setExpandedIds((prev) => ({ ...prev, [parentId]: true }));
      }
      openPage({
        workspaceId: activeWorkspaceId,
        pageId: created.id,
        title: created.title,
        icon: created.icon,
      });
      onSelectPageAfter?.();
    } catch (err) {
      pushToast({ title: "创建失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleCommitRename = async (node: PageNode) => {
    setRenamingId(null);
    if (!activeWorkspaceId) return;
    const trimmed = renameDraft.trim() || "无标题";
    if (trimmed === node.title) return;
    try {
      await updatePageMeta({
        workspace_id: activeWorkspaceId,
        page_id: node.id,
        title: trimmed,
      });
      syncTabMeta(node.id, { title: trimmed });
    } catch (err) {
      pushToast({ title: "重命名失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleDuplicate = async (node: PageNode) => {
    if (!activeWorkspaceId) return;
    try {
      const created = await createPage({
        workspace_id: activeWorkspaceId,
        parent_id: node.parent_id,
        after_page_id: node.id,
        node_type: node.node_type,
        title: `${node.title} (副本)`,
        icon: node.icon,
        template_id: node.node_type === "document" ? node.id : null,
      });
      openPage({
        workspaceId: activeWorkspaceId,
        pageId: created.id,
        title: created.title,
        icon: created.icon,
      });
    } catch (err) {
      pushToast({ title: "创建副本失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleTrash = async (node: PageNode) => {
    if (!activeWorkspaceId) return;
    try {
      const affected = await trashPage(activeWorkspaceId, node.id);
      removeTabsForPages(affected.length > 0 ? affected : [node.id]);
      pushToast({ title: `已移入回收站：${node.title}`, variant: "info" });
    } catch (err) {
      pushToast({ title: "移至回收站失败", description: formatAppError(err), variant: "error" });
    }
  };

  const isDescendant = (sourceId: string, candidateId: string): boolean => {
    let cur = pageTree.find((n) => n.id === candidateId);
    while (cur && cur.parent_id) {
      if (cur.parent_id === sourceId) return true;
      cur = pageTree.find((n) => n.id === cur?.parent_id);
    }
    return false;
  };

  const handleDropOnNode = async (target: PageNode, position: DropPosition) => {
    const sourceId = draggedId;
    setDraggedId(null);
    setDropTarget(null);
    if (!activeWorkspaceId || !sourceId || sourceId === target.id) return;
    if (isDescendant(sourceId, target.id)) return;

    try {
      if (position === "inside") {
        const kids = childrenMap.get(target.id) ?? [];
        const lastKey = kids.length > 0 ? kids[kids.length - 1].order_key : null;
        await movePage({
          workspace_id: activeWorkspaceId,
          page_id: sourceId,
          new_parent_id: target.id,
          prev_order_key: lastKey,
          next_order_key: null,
        });
        setExpandedIds((prev) => ({ ...prev, [target.id]: true }));
      } else {
        const siblings = (childrenMap.get(target.parent_id ?? null) ?? []).filter(
          (n) => n.id !== sourceId,
        );
        const targetIdx = siblings.findIndex((n) => n.id === target.id);
        const prevKey =
          position === "before"
            ? targetIdx > 0
              ? siblings[targetIdx - 1].order_key
              : null
            : target.order_key;
        const nextKey =
          position === "before"
            ? target.order_key
            : targetIdx >= 0 && targetIdx < siblings.length - 1
              ? siblings[targetIdx + 1].order_key
              : null;

        await movePage({
          workspace_id: activeWorkspaceId,
          page_id: sourceId,
          new_parent_id: target.parent_id ?? null,
          prev_order_key: prevKey,
          next_order_key: nextKey,
        });
      }
    } catch (err) {
      pushToast({ title: "移动页面失败", description: formatAppError(err), variant: "error" });
    }
  };

  const renderTreeNode = (node: PageNode, depth: number): React.ReactNode => {
    const kids = childrenMap.get(node.id) ?? [];
    const hasExpandable = kids.length > 0 || node.node_type === "folder";
    const isExpanded = Boolean(expandedIds[node.id]);
    const isActive = node.id === activePageId;
    const dropPos = dropTarget?.id === node.id ? dropTarget.position : null;

    const dropClass =
      dropPos === "before"
        ? "cn-tree-drop-before"
        : dropPos === "after"
          ? "cn-tree-drop-after"
          : dropPos === "inside"
            ? "cn-tree-drop-inside"
            : "";

    return (
      <div key={node.id}>
        <div
          draggable={renamingId !== node.id}
          onDragStart={(e) => {
            setDraggedId(node.id);
            e.dataTransfer.effectAllowed = "move";
            e.dataTransfer.setData("text/plain", node.id);
          }}
          onDragEnd={() => {
            setDraggedId(null);
            setDropTarget(null);
          }}
          onDragOver={(e) => {
            if (!draggedId || draggedId === node.id) return;
            e.preventDefault();
            const rect = e.currentTarget.getBoundingClientRect();
            const relY = (e.clientY - rect.top) / rect.height;
            const pos: DropPosition =
              relY < 0.25 ? "before" : relY > 0.75 ? "after" : "inside";
            setDropTarget({ id: node.id, position: pos });
          }}
          onDrop={(e) => {
            e.preventDefault();
            if (dropTarget?.id === node.id) {
              void handleDropOnNode(node, dropTarget.position);
            }
          }}
          style={{ paddingLeft: `${8 + depth * 14}px` }}
          className={`group flex h-8 cursor-pointer items-center gap-1 rounded-md pr-1 text-[13px] transition-colors ${
            isActive
              ? "bg-[var(--cn-accent-soft)] font-medium text-[var(--cn-accent)]"
              : "text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
          } ${dropClass}`}
          onClick={() => {
            if (!activeWorkspaceId || renamingId === node.id) return;
            openPage({
              workspaceId: activeWorkspaceId,
              pageId: node.id,
              title: node.title,
              icon: node.icon,
            });
            onSelectPageAfter?.();
          }}
        >
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              toggleExpand(node.id);
            }}
            className={`flex h-5 w-5 shrink-0 items-center justify-center rounded text-[var(--cn-text-muted)] hover:bg-[var(--cn-bg-active)] ${
              hasExpandable ? "visible" : "invisible"
            }`}
            aria-label={isExpanded ? "折叠" : "展开"}
          >
            {isExpanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
          </button>

          <span className="shrink-0 text-sm">
            {node.icon ||
              (node.node_type === "folder"
                ? "📁"
                : node.node_type === "database"
                  ? "🗂️"
                  : "📄")}
          </span>

          {renamingId === node.id ? (
            <input
              type="text"
              value={renameDraft}
              autoFocus
              onClick={(e) => e.stopPropagation()}
              onChange={(e) => setRenameDraft(e.target.value)}
              onBlur={() => void handleCommitRename(node)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void handleCommitRename(node);
                if (e.key === "Escape") setRenamingId(null);
              }}
              className="h-6 min-w-0 flex-1 rounded border border-[var(--cn-accent)] bg-[var(--cn-bg-app)] px-1.5 text-xs text-[var(--cn-text-primary)] outline-none"
            />
          ) : (
            <span className="min-w-0 flex-1 truncate">{node.title || "无标题"}</span>
          )}

          {/* Hover actions */}
          <div
            className="flex shrink-0 items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100"
            onClick={(e) => e.stopPropagation()}
          >
            <IconButton
              label="新建子文档"
              size="xs"
              onClick={() => void handleCreateNode("document", node.id)}
            >
              <Plus size={13} />
            </IconButton>

            <Popover
              placement="bottom-end"
              trigger={
                <IconButton label="更多操作" size="xs">
                  <MoreHorizontal size={13} />
                </IconButton>
              }
              content={(close) => (
                <div className="w-44 space-y-0.5 p-1">
                  <button
                    type="button"
                    onClick={() => {
                      setRenamingId(node.id);
                      setRenameDraft(node.title);
                      close();
                    }}
                    className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                  >
                    <Pencil size={13} /> 重命名
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      if (activeWorkspaceId) {
                        void updatePageMeta({
                          workspace_id: activeWorkspaceId,
                          page_id: node.id,
                          is_favorite: !node.is_favorite,
                        });
                      }
                      close();
                    }}
                    className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                  >
                    <Star size={13} /> {node.is_favorite ? "取消收藏" : "加入收藏"}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      void handleCreateNode("folder", node.id);
                      close();
                    }}
                    className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                  >
                    <FolderPlus size={13} /> 新建子文件夹
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      void handleDuplicate(node);
                      close();
                    }}
                    className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                  >
                    <Copy size={13} /> 创建副本
                  </button>
                  {node.node_type === "document" && (
                    <button
                      type="button"
                      onClick={() => {
                        if (activeWorkspaceId) {
                          void updatePageMeta({
                            workspace_id: activeWorkspaceId,
                            page_id: node.id,
                            is_template: !node.is_template,
                          });
                        }
                        close();
                      }}
                      className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                    >
                      <LayoutTemplate size={13} /> {node.is_template ? "移出模板库" : "设为模板"}
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      openInSplit(node.id);
                      close();
                    }}
                    className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                  >
                    <Columns2 size={13} /> 右侧分屏打开
                  </button>
                  <div className="my-1 border-t border-[var(--cn-border)]" />
                  <button
                    type="button"
                    onClick={() => {
                      void handleTrash(node);
                      close();
                    }}
                    className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-xs text-[var(--cn-danger)] hover:bg-[var(--cn-danger-soft)]"
                  >
                    <Trash2 size={13} /> 移至回收站
                  </button>
                </div>
              )}
            />
          </div>
        </div>

        {isExpanded && kids.length > 0 && (
          <div>{kids.map((child) => renderTreeNode(child, depth + 1))}</div>
        )}
      </div>
    );
  };

  const rootNodes = childrenMap.get(null) ?? [];

  return (
    <aside
      className={`flex h-full flex-col overflow-hidden border-r border-[var(--cn-border)] bg-[var(--cn-bg-sidebar)] select-none ${className}`}
    >
      <div className="flex h-12 shrink-0 items-center gap-2 px-3.5 pt-1">
        <CloudNotesLogo size={34} />
        <span className="text-base font-semibold tracking-tight text-[var(--cn-text-primary)]">
          CloudNotes
        </span>
      </div>

      {/* Workspace Switcher Dropdown */}
      <div className="shrink-0 p-2">
        <Popover
          className="w-full"
          contentClassName="w-60"
          trigger={
            <button
              type="button"
              className="flex w-full items-center justify-between gap-2 rounded-lg border border-transparent px-2 py-1.5 text-left transition-colors hover:border-[var(--cn-border)] hover:bg-[var(--cn-bg-hover)]"
            >
              <div className="flex min-w-0 items-center gap-2">
                <span
                  className="h-5 w-1 shrink-0 rounded-full"
                  style={{ background: activeWorkspace?.accent_color || "var(--cn-accent)" }}
                />
                <span className="text-base leading-none">{activeWorkspace?.icon || "📚"}</span>
                <span className="truncate text-sm font-semibold text-[var(--cn-text-primary)]">
                  {activeWorkspace?.name || "选择工作空间"}
                </span>
              </div>
              <ChevronDown size={14} className="shrink-0 text-[var(--cn-text-muted)]" />
            </button>
          }
          content={(close) => (
            <div className="space-y-1 p-1">
              <div className="px-2 py-1 text-[11px] font-semibold text-[var(--cn-text-muted)]">
                加密工作空间
              </div>
              {workspaces.map((ws) => {
                const isCur = ws.id === activeWorkspaceId;
                return (
                  <button
                    key={ws.id}
                    type="button"
                    onClick={() => {
                      void handleSelectWorkspace(ws.id);
                      close();
                    }}
                    className={`flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs ${
                      isCur
                        ? "bg-[var(--cn-accent-soft)] font-medium text-[var(--cn-accent)]"
                        : "text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                    }`}
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      <span
                        className="h-3.5 w-1 shrink-0 rounded-full"
                        style={{ background: ws.accent_color || "var(--cn-accent)" }}
                      />
                      <span>{ws.icon || "📚"}</span>
                      <span className="truncate">{ws.name}</span>
                    </span>
                    <span className="flex shrink-0 items-center gap-1">
                      {ws.is_locked && (
                        <Lock size={12} className="text-[var(--cn-warning)]" />
                      )}
                      {isCur && <Check size={13} />}
                    </span>
                  </button>
                );
              })}
              <div className="my-1 border-t border-[var(--cn-border)]" />
              <button
                type="button"
                onClick={() => {
                  setCreateWorkspaceOpen(true);
                  close();
                }}
                className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-xs font-medium text-[var(--cn-accent)] hover:bg-[var(--cn-accent-soft)]"
              >
                <Plus size={14} /> 新建工作空间
              </button>
            </div>
          )}
        />

        {/* Quick Search & Quick Capture Buttons */}
        <button
          type="button"
          onClick={() => { useTabsStore.getState().openHome(); onSelectPageAfter?.(); }}
          className={`mt-2 flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium ${!activeTabId
            ? "bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]" : "hover:bg-[var(--cn-bg-hover)]"}`}
        >
          <House size={15} /> 工作台
        </button>
        <div className="mt-2 grid grid-cols-2 gap-1.5">
          <button
            type="button"
            onClick={() => setCommandPaletteOpen(true)}
            className="flex h-8 items-center justify-between rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 text-xs text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)]"
          >
            <span className="flex items-center gap-1.5">
              <Search size={13} /> 搜索
            </span>
            <kbd className="text-[10px] text-[var(--cn-text-muted)]">⌘K</kbd>
          </button>
          <button
            type="button"
            onClick={() => setQuickCaptureOpen(true)}
            className="flex h-8 items-center justify-center gap-1.5 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 text-xs text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)]"
          >
            <Sparkles size={13} className="text-[var(--cn-accent)]" /> 速记
          </button>
        </div>
      </div>

      {/* Scrollable Navigation Sections */}
      <div className="flex-1 space-y-4 overflow-y-auto px-2 py-2">
        {/* Favorites */}
        {favorites.length > 0 && (
          <div>
            <div className="mb-1 px-2 text-[11px] font-semibold text-[var(--cn-text-muted)]">
              收藏夹
            </div>
            <div className="space-y-0.5">
              {favorites.map((node) => (
                <button
                  key={node.id}
                  type="button"
                  onClick={() => {
                    if (!activeWorkspaceId) return;
                    openPage({
                      workspaceId: activeWorkspaceId,
                      pageId: node.id,
                      title: node.title,
                      icon: node.icon,
                    });
                    onSelectPageAfter?.();
                  }}
                  className={`flex h-7 w-full items-center gap-2 rounded-md px-2 text-left text-xs ${
                    node.id === activePageId
                      ? "bg-[var(--cn-accent-soft)] font-medium text-[var(--cn-accent)]"
                      : "text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                  }`}
                >
                  <span>
                    {node.icon ||
                      (node.node_type === "folder"
                        ? "📁"
                        : node.node_type === "database"
                          ? "🗂️"
                          : "📄")}
                  </span>
                  <span className="truncate">{node.title}</span>
                </button>
              ))}
            </div>
          </div>
        )}

        {/* Page & Folder Tree */}
        <div>
          <div className="mb-1 flex items-center justify-between px-2">
            <span className="text-[11px] font-semibold text-[var(--cn-text-muted)]">
              文档与文件夹
            </span>
            <div className="flex items-center gap-0.5">
              <IconButton
                label="新建文档"
                size="xs"
                onClick={() => void handleCreateNode("document", null)}
              >
                <FilePlus2 size={13} />
              </IconButton>
              <IconButton
                label="新建文件夹"
                size="xs"
                onClick={() => void handleCreateNode("folder", null)}
              >
                <FolderPlus size={13} />
              </IconButton>
              <IconButton
                label="新建多维表"
                size="xs"
                onClick={() => void handleCreateDatabase(null)}
              >
                <Database size={13} />
              </IconButton>
            </div>
          </div>

          {rootNodes.length === 0 ? (
            <div className="rounded-lg border border-dashed border-[var(--cn-border)] px-3 py-4 text-center text-xs text-[var(--cn-text-muted)]">
              暂无页面，点击上方按钮新建文档或文件夹
            </div>
          ) : (
            <div className="space-y-0.5">
              {rootNodes.map((node) => renderTreeNode(node, 0))}
            </div>
          )}
        </div>

        {/* Templates */}
        {templates.length > 0 && (
          <div>
            <div className="mb-1 px-2 text-[11px] font-semibold text-[var(--cn-text-muted)]">
              页面模板（点击新建）
            </div>
            <div className="space-y-0.5">
              {templates.map((tpl) => (
                <button
                  key={tpl.id}
                  type="button"
                  onClick={() => void handleCreateNode("document", null, tpl.id)}
                  className="flex h-7 w-full items-center gap-2 rounded-md px-2 text-left text-xs text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
                >
                  <LayoutTemplate size={13} />
                  <span className="truncate">{tpl.title}</span>
                </button>
              ))}
            </div>
          </div>
        )}
      </div>

      {/* Footer: Trash + Encryption Indicator */}
      <div className="shrink-0 border-t border-[var(--cn-border)] p-2">
        <OfflineIndicator />
        <button
          type="button"
          onClick={() => setTrashOpen(true)}
          className="flex h-8 w-full items-center justify-between rounded-md px-2 text-xs text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
        >
          <span className="flex items-center gap-2">
            <Trash2 size={14} /> 回收站
          </span>
          {trash.length > 0 && (
            <Badge variant="default" size="sm">
              {trash.length}
            </Badge>
          )}
        </button>

        <div className="mt-1 flex flex-wrap items-center justify-end gap-1.5">
          <div className="mr-auto flex items-center gap-1.5 pl-2 text-[11px] text-[var(--cn-text-muted)]">
            <ShieldCheck size={12} className="text-[var(--cn-success)]" />
            <span>{isTauriRuntime() ? "SQLCipher 全库端到端加密" : "SQLCipher 服务器加密存储"}</span>
          </div>
          <LogoutButton />
        </div>
      </div>
    </aside>
  );
}
