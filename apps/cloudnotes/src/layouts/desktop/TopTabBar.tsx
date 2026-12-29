import { Badge, IconButton, Popover, ThemeSwitcher, useToast } from "@cloudnotes/ui";
import {
  AlertCircle,
  CheckCircle2,
  Cloud,
  Columns2,
  House,
  Lock,
  PanelLeft,
  PanelRight,
  Pin,
  PinOff,
  Plus,
  RefreshCw,
  Settings,
  Sparkles,
  X,
} from "lucide-react";
import React, { useMemo, useState } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { OfflineIndicator } from "@/features/connection/OfflineIndicator";
import { formatAppError, isTauriRuntime } from "@/lib/ipc";
import { useSecurityStore } from "@/stores/securityStore";
import { useTabsStore, type TabEntry } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export function TopTabBar() {
  const { pushToast } = useToast();
  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const syncStatus = useWorkspaceStore((s) => s.syncStatus);
  const syncing = useWorkspaceStore((s) => s.syncing);
  const createPage = useWorkspaceStore((s) => s.createPage);
  const triggerSync = useWorkspaceStore((s) => s.triggerSync);

  const tabs = useTabsStore((s) => s.tabs);
  const activeTabId = useTabsStore((s) => s.activeTabId);
  const splitPageId = useTabsStore((s) => s.splitPageId);
  const openPage = useTabsStore((s) => s.openPage);
  const activateTab = useTabsStore((s) => s.activateTab);
  const closeTab = useTabsStore((s) => s.closeTab);
  const closeOtherTabs = useTabsStore((s) => s.closeOtherTabs);
  const closeRightTabs = useTabsStore((s) => s.closeRightTabs);
  const togglePinTab = useTabsStore((s) => s.togglePinTab);
  const openInSplit = useTabsStore((s) => s.openInSplit);
  const toggleSplit = useTabsStore((s) => s.toggleSplit);

  const theme = useUiStore((s) => s.theme);
  const setTheme = useUiStore((s) => s.setTheme);
  const sidebarOpen = useUiStore((s) => s.sidebarOpen);
  const toggleSidebar = useUiStore((s) => s.toggleSidebar);
  const inspectorOpen = useUiStore((s) => s.inspectorOpen);
  const toggleInspector = useUiStore((s) => s.toggleInspector);
  const setQuickCaptureOpen = useUiStore((s) => s.setQuickCaptureOpen);
  const openSettings = useUiStore((s) => s.openSettings);

  const lock = useSecurityStore((s) => s.lock);
  const immediateDeep = useSecurityStore((s) => s.status?.policy.immediate_deep_lock ?? false);

  const [contextMenuTab, setContextMenuTab] = useState<{
    tab: TabEntry;
    x: number;
    y: number;
  } | null>(null);

  const activeWorkspace = useMemo(
    () => workspaces.find((w) => w.id === activeWorkspaceId) ?? null,
    [workspaces, activeWorkspaceId],
  );

  const handleNewTab = async () => {
    if (!activeWorkspaceId) return;
    try {
      const created = await createPage({
        workspace_id: activeWorkspaceId,
        node_type: "document",
        title: "无标题文档",
      });
      openPage({
        workspaceId: activeWorkspaceId,
        pageId: created.id,
        title: created.title,
        icon: created.icon,
      });
    } catch (err) {
      pushToast({ title: "新建页面失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleSyncBadgeClick = async () => {
    if (!syncStatus || syncStatus.provider === "none") {
      openSettings("sync");
      return;
    }
    try {
      const report = await triggerSync();
      pushToast({
        title: "云端同步完成",
        description: `推送 ${report.pushed_ops} 条 / 拉取 ${report.pulled_ops} 条变更`,
        variant: report.conflicts.length > 0 ? "warning" : "success",
      });
    } catch (err) {
      pushToast({ title: "云同步失败", description: formatAppError(err), variant: "error" });
    }
  };

  const renderSyncBadge = () => {
    if (syncing) {
      return (
        <Badge variant="accent" size="sm" className="cursor-pointer">
          <RefreshCw size={11} className="animate-spin" />
          同步中
        </Badge>
      );
    }
    if (!syncStatus || syncStatus.provider === "none") {
      return (
        <Badge variant="default" size="sm" className="cursor-pointer">
          <Cloud size={11} />
          本地加密
        </Badge>
      );
    }
    if (syncStatus.state === "error" || syncStatus.state === "conflict_detected") {
      return (
        <Badge variant="warning" size="sm" className="cursor-pointer">
          <AlertCircle size={11} />
          {syncStatus.conflicts.length > 0 ? `冲突 ${syncStatus.conflicts.length}` : "同步异常"}
        </Badge>
      );
    }
    return (
      <Badge variant="success" size="sm" className="cursor-pointer">
        <CheckCircle2 size={11} />
        {syncStatus.pending_ops_count > 0 ? `待同步 ${syncStatus.pending_ops_count}` : "已同步"}
      </Badge>
    );
  };

  return (
    <header className="relative shrink-0 select-none border-b border-[var(--cn-border)] bg-[var(--cn-bg-sidebar)]">
      {/* Workspace Accent Stripe */}
      <div
        className="h-[2.5px] w-full"
        style={{ background: activeWorkspace?.accent_color || "var(--cn-accent)" }}
      />

      <div className="flex h-10 items-center gap-1 px-2">
        {!sidebarOpen && <><CloudNotesLogo size={30} alt="CloudNotes" /><OfflineIndicator compact /></>}
        <IconButton
          label={sidebarOpen ? "收起侧边栏 (Ctrl+B)" : "展开侧边栏 (Ctrl+B)"}
          size="sm"
          active={sidebarOpen}
          onClick={toggleSidebar}
        >
          <PanelLeft size={15} />
        </IconButton>

        {/* Scrollable Tabs Strip */}
        <IconButton label="工作台" size="sm" active={!activeTabId} onClick={() => useTabsStore.getState().openHome()}>
          <House size={16} />
        </IconButton>
        <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto px-1">
          {tabs.map((tab) => {
            const active = tab.id === activeTabId;
            return (
              <div
                key={tab.id}
                role="tab"
                aria-selected={active}
                onClick={() => activateTab(tab.id)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setContextMenuTab({ tab, x: e.clientX, y: e.clientY });
                }}
                className={`group flex h-8 max-w-[200px] min-w-[90px] shrink-0 cursor-pointer items-center gap-1.5 rounded-md border px-2.5 text-xs transition-colors ${
                  active
                    ? "border-[var(--cn-border)] bg-[var(--cn-bg-app)] font-medium text-[var(--cn-text-primary)] shadow-2xs"
                    : "border-transparent bg-transparent text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
                }`}
              >
                {tab.pinned && <Pin size={11} className="shrink-0 text-[var(--cn-accent)]" />}
                <span className="shrink-0 text-xs">{tab.icon || "📄"}</span>
                <span className="min-w-0 flex-1 truncate">{tab.title || "无标题"}</span>
                {!tab.pinned && (
                  <button
                    type="button"
                    aria-label="关闭标签"
                    onClick={(e) => {
                      e.stopPropagation();
                      closeTab(tab.id);
                    }}
                    className="flex h-4 w-4 shrink-0 items-center justify-center rounded opacity-0 transition-opacity hover:bg-[var(--cn-bg-active)] group-hover:opacity-100"
                  >
                    <X size={11} />
                  </button>
                )}
              </div>
            );
          })}

          <IconButton
            label="新建文档标签 (Ctrl+T)"
            size="sm"
            onClick={() => void handleNewTab()}
          >
            <Plus size={15} />
          </IconButton>
        </div>

        {/* Right Utility Controls */}
        <div className="flex shrink-0 items-center gap-1">
          {isTauriRuntime() && <button
            type="button"
            onClick={() => void handleSyncBadgeClick()}
            className="border-0 bg-transparent p-0"
            title="点击触发同步或打开云同步设置"
          >
            {renderSyncBadge()}
          </button>}

          <IconButton
            label="快速速记 (Ctrl+Shift+N)"
            size="sm"
            onClick={() => setQuickCaptureOpen(true)}
          >
            <Sparkles size={15} />
          </IconButton>

          <IconButton
            label="双栏分屏视图 (Ctrl+\)"
            size="sm"
            active={Boolean(splitPageId)}
            onClick={toggleSplit}
          >
            <Columns2 size={15} />
          </IconButton>

          <Popover
            placement="bottom-end"
            trigger={
              <div className="hidden lg:block">
                <ThemeSwitcher value={theme} onChange={setTheme} compact />
              </div>
            }
            content={() => <ThemeSwitcher value={theme} onChange={setTheme} />}
          />

          <IconButton
            label="右侧检查器（目录 / 反向链接 / 快照）"
            size="sm"
            active={inspectorOpen}
            onClick={toggleInspector}
          >
            <PanelRight size={15} />
          </IconButton>

          <IconButton
            label="设置"
            size="sm"
            onClick={() => openSettings("security")}
          >
            <Settings size={15} />
          </IconButton>

          <IconButton
            label="立即锁定工作区 (Ctrl+Shift+L)"
            size="sm"
            variant="danger"
            onClick={() => void lock(immediateDeep)}
          >
            <Lock size={15} />
          </IconButton>
        </div>
      </div>

      {/* Tab Context Menu */}
      {contextMenuTab && (
        <div
          className="fixed inset-0 z-50"
          onClick={() => setContextMenuTab(null)}
          onContextMenu={(e) => {
            e.preventDefault();
            setContextMenuTab(null);
          }}
        >
          <div
            style={{ top: contextMenuTab.y, left: contextMenuTab.x }}
            className="fixed min-w-[164px] rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-1 shadow-lg"
            onClick={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              onClick={() => {
                togglePinTab(contextMenuTab.tab.id);
                setContextMenuTab(null);
              }}
              className="flex w-full items-center gap-2 rounded px-2.5 py-1.5 text-left text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
            >
              {contextMenuTab.tab.pinned ? <PinOff size={13} /> : <Pin size={13} />}
              {contextMenuTab.tab.pinned ? "取消固定标签" : "固定标签"}
            </button>
            <button
              type="button"
              onClick={() => {
                openInSplit(contextMenuTab.tab.pageId);
                setContextMenuTab(null);
              }}
              className="flex w-full items-center gap-2 rounded px-2.5 py-1.5 text-left text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
            >
              <Columns2 size={13} />
              在右侧分屏打开
            </button>
            <div className="my-1 border-t border-[var(--cn-border)]" />
            {!contextMenuTab.tab.pinned && (
              <button
                type="button"
                onClick={() => {
                  closeTab(contextMenuTab.tab.id);
                  setContextMenuTab(null);
                }}
                className="flex w-full items-center gap-2 rounded px-2.5 py-1.5 text-left text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
              >
                关闭此标签
              </button>
            )}
            <button
              type="button"
              onClick={() => {
                closeOtherTabs(contextMenuTab.tab.id);
                setContextMenuTab(null);
              }}
              className="flex w-full items-center gap-2 rounded px-2.5 py-1.5 text-left text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
            >
              关闭其他标签
            </button>
            <button
              type="button"
              onClick={() => {
                closeRightTabs(contextMenuTab.tab.id);
                setContextMenuTab(null);
              }}
              className="flex w-full items-center gap-2 rounded px-2.5 py-1.5 text-left text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
            >
              关闭右侧标签
            </button>
          </div>
        </div>
      )}
    </header>
  );
}
