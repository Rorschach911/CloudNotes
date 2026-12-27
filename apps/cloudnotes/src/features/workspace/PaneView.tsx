import { Button, EmptyState, useToast } from "@cloudnotes/ui";
import { Lock } from "lucide-react";
import React, { useEffect, useMemo } from "react";
import { Workbench } from "./Workbench";
import { recordVisit } from "@/lib/workbench";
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
  const setUnlockWorkspaceModalId = useUiStore((s) => s.setUnlockWorkspaceModalId);

  const activeWorkspace = useMemo(
    () => workspaces.find((w) => w.id === workspaceId) ?? null,
    [workspaces, workspaceId],
  );

  const pageNode = useMemo(
    () => (pageId ? pageTree.find((n) => n.id === pageId) ?? null : null),
    [pageTree, pageId],
  );

  useEffect(() => {
    if (!workspaceId || !pageId || !pageNode?.id || activeWorkspace?.is_locked) return;
    void recordVisit(workspaceId, pageId).catch(() => {});
  }, [workspaceId, pageId, pageNode?.id, activeWorkspace?.is_locked]);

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

  if (!workspaceId || !activeWorkspace) {
    return <div className="grid h-full place-items-center text-sm text-[var(--cn-text-muted)]">
      请在侧栏选择或创建工作空间
    </div>;
  }

  if (!pageId) {
    return <Workbench key={workspaceId} workspace={activeWorkspace} create={handleQuickCreate} database={handleQuickCreateDatabase} />;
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
