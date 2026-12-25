import { Button, EmptyState, useToast } from "@cloudnotes/ui";
import { Database, FilePlus2, FolderPlus, Lock, Search, Sparkles } from "lucide-react";
import React, { useMemo } from "react";
import { DatabaseView } from "@/features/database/DatabaseView";
import { DocumentView } from "@/features/document/DocumentView";
import { FolderView } from "@/features/folder/FolderView";
import { createDatabase, formatAppError } from "@/lib/ipc";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export interface PaneViewProps {
  workspaceId: string | null;
  pageId: string | null;
  pane: "left" | "right";
  isMobile?: boolean;
}

export function PaneView({
  workspaceId,
  pageId,
  pane,
  isMobile = false,
}: PaneViewProps) {
  const { pushToast } = useToast();
  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const pageTree = useWorkspaceStore((s) => s.pageTree);
  const createPage = useWorkspaceStore((s) => s.createPage);
  const loadPageTree = useWorkspaceStore((s) => s.loadPageTree);
  const openPage = useTabsStore((s) => s.openPage);
  const setActivePane = useTabsStore((s) => s.setActivePane);
  const setCommandPaletteOpen = useUiStore((s) => s.setCommandPaletteOpen);
  const setQuickCaptureOpen = useUiStore((s) => s.setQuickCaptureOpen);
  const setUnlockWorkspaceModalId = useUiStore((s) => s.setUnlockWorkspaceModalId);

  const activeWorkspace = useMemo(
    () => workspaces.find((w) => w.id === workspaceId) ?? null,
    [workspaces, workspaceId],
  );

  const pageNode = useMemo(
    () => (pageId ? pageTree.find((n) => n.id === pageId) ?? null : null),
    [pageTree, pageId],
  );

  const handleQuickCreate = async (nodeType: "document" | "folder") => {
    if (!workspaceId) return;
    try {
      const created = await createPage({
        workspace_id: workspaceId,
        node_type: nodeType,
        title: nodeType === "folder" ? "新建文件夹" : "无标题文档",
        icon: nodeType === "folder" ? "📁" : "📝",
      });
      openPage({
        workspaceId,
        pageId: created.id,
        title: created.title,
        icon: created.icon,
        pane,
      });
    } catch (err) {
      pushToast({ title: "创建失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleQuickCreateDatabase = async () => {
    if (!workspaceId) return;
    try {
      const created = await createDatabase({
        workspace_id: workspaceId,
        title: "🗂️ 未命名多维表",
        icon: "🗂️",
        is_inline: false,
      });
      await loadPageTree(workspaceId);
      if (created.database.page_id) {
        openPage({
          workspaceId,
          pageId: created.database.page_id,
          title: created.database.title,
          icon: created.database.icon,
          pane,
        });
      }
    } catch (err) {
      pushToast({ title: "创建多维表失败", description: formatAppError(err), variant: "error" });
    }
  };

  // Locked Independent Workspace prompt
  if (activeWorkspace && activeWorkspace.is_locked) {
    return (
      <div
        className="flex h-full items-center justify-center bg-[var(--cn-bg-app)] p-6"
        onMouseDown={() => setActivePane(pane)}
      >
        <EmptyState
          icon={<Lock size={22} />}
          title={`独立加密工作空间「${activeWorkspace.name}」已锁定`}
          description="该工作空间使用独立密码保护，解锁后即可访问其中的文档与加密附件。"
          action={
            <Button
              variant="primary"
              size="md"
              onClick={() => setUnlockWorkspaceModalId(activeWorkspace.id)}
            >
              输入独立密码解锁
            </Button>
          }
        />
      </div>
    );
  }

  if (!workspaceId || !pageId) {
    return (
      <div
        className="flex h-full items-center justify-center bg-[var(--cn-bg-app)] p-6"
        onMouseDown={() => setActivePane(pane)}
      >
        <EmptyState
          icon={<Sparkles size={22} />}
          title={activeWorkspace ? `${activeWorkspace.icon || "📚"} ${activeWorkspace.name}` : "CloudNotes 零知识加密笔记"}
          description="选择一个页面开始编辑，或创建新的块级文档 / FlowUs 风格加密文件夹。"
          action={
            <div className="mt-2 flex flex-wrap items-center justify-center gap-2">
              <Button
                variant="primary"
                size="sm"
                leftIcon={<FilePlus2 size={14} />}
                onClick={() => void handleQuickCreate("document")}
                disabled={!workspaceId}
              >
                新建文档
              </Button>
              <Button
                variant="secondary"
                size="sm"
                leftIcon={<FolderPlus size={14} />}
                onClick={() => void handleQuickCreate("folder")}
                disabled={!workspaceId}
              >
                新建文件夹
              </Button>
              <Button
                variant="secondary"
                size="sm"
                leftIcon={<Database size={14} />}
                onClick={() => void handleQuickCreateDatabase()}
                disabled={!workspaceId}
              >
                新建多维表
              </Button>
              <Button
                variant="ghost"
                size="sm"
                leftIcon={<Search size={14} />}
                onClick={() => setCommandPaletteOpen(true)}
              >
                搜索 (Ctrl+K)
              </Button>
              <Button
                variant="ghost"
                size="sm"
                leftIcon={<Sparkles size={14} />}
                onClick={() => setQuickCaptureOpen(true)}
              >
                速记 (Ctrl+Shift+N)
              </Button>
            </div>
          }
        />
      </div>
    );
  }

  const isFolder = pageNode?.node_type === "folder";
  const isDatabase = pageNode?.node_type === "database";

  return (
    <div
      className="h-full w-full overflow-hidden"
      onMouseDown={() => setActivePane(pane)}
    >
      {isFolder ? (
        <FolderView workspaceId={workspaceId} folderId={pageId} pane={pane} />
      ) : isDatabase ? (
        <DatabaseView workspaceId={workspaceId} pageId={pageId} pane={pane} />
      ) : (
        <DocumentView
          workspaceId={workspaceId}
          pageId={pageId}
          pane={pane}
          isMobile={isMobile}
        />
      )}
    </div>
  );
}
