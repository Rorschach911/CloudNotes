import { IconButton, Modal } from "@cloudnotes/ui";
import {
  Clock,
  FolderTree,
  Lock,
  Menu,
  PanelRight,
  PlusCircle,
  Search,
  Settings,
  X,
} from "lucide-react";
import React, { useEffect, useMemo } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { OfflineIndicator } from "@/features/connection/OfflineIndicator";
import { PaneView } from "@/features/workspace/PaneView";
import { RightInspector } from "@/layouts/desktop/RightInspector";
import { Sidebar } from "@/layouts/desktop/Sidebar";
import { formatDateTime } from "@/lib/format";
import { useSecurityStore } from "@/stores/securityStore";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export function MobileShell() {
  const shellRef = React.useRef<HTMLDivElement>(null);
  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const pageTree = useWorkspaceStore((s) => s.pageTree);

  const tabs = useTabsStore((s) => s.tabs);
  const activeTabId = useTabsStore((s) => s.activeTabId);
  const recentPageIds = useTabsStore((s) => s.recentPageIds);
  const openPage = useTabsStore((s) => s.openPage);

  const mobileDrawerOpen = useUiStore((s) => s.mobileDrawerOpen);
  const setMobileDrawerOpen = useUiStore((s) => s.setMobileDrawerOpen);
  const mobileRecentOpen = useUiStore((s) => s.mobileRecentOpen);
  const setMobileRecentOpen = useUiStore((s) => s.setMobileRecentOpen);
  const mobileEditing = useUiStore((s) => s.mobileEditing);
  const setMobileEditing = useUiStore((s) => s.setMobileEditing);
  const inspectorOpen = useUiStore((s) => s.inspectorOpen);
  const setInspectorOpen = useUiStore((s) => s.setInspectorOpen);
  const setCommandPaletteOpen = useUiStore((s) => s.setCommandPaletteOpen);
  const setQuickCaptureOpen = useUiStore((s) => s.setQuickCaptureOpen);
  const openSettings = useUiStore((s) => s.openSettings);

  const lock = useSecurityStore((s) => s.lock);
  const immediateDeep = useSecurityStore((s) => s.status?.policy.immediate_deep_lock ?? false);

  const activeWorkspace = useMemo(
    () => workspaces.find((w) => w.id === activeWorkspaceId) ?? null,
    [workspaces, activeWorkspaceId],
  );

  const activeTab = useMemo(
    () => tabs.find((t) => t.id === activeTabId) ?? null,
    [tabs, activeTabId],
  );

  const recentPages = useMemo(() => {
    const byId = new Map(pageTree.map((n) => [n.id, n]));
    const fromHistory = recentPageIds
      .map((id) => byId.get(id))
      .filter((n): n is NonNullable<typeof n> => Boolean(n && !n.is_deleted));
    if (fromHistory.length > 0) return fromHistory;
    return [...pageTree]
      .filter((n) => !n.is_deleted)
      .sort((a, b) => b.updated_at - a.updated_at)
      .slice(0, 12);
  }, [pageTree, recentPageIds]);

  // Auto-hide bottom nav while soft keyboard / editor is actively focused
  useEffect(() => {
    const handleFocusIn = (e: FocusEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest(".ProseMirror") || target?.isContentEditable) {
        setMobileEditing(true);
      }
    };
    const handleFocusOut = () => {
      window.setTimeout(() => {
        const active = document.activeElement as HTMLElement | null;
        if (!active?.closest(".ProseMirror") && !active?.isContentEditable) {
          setMobileEditing(false);
        }
      }, 120);
    };
    document.addEventListener("focusin", handleFocusIn);
    document.addEventListener("focusout", handleFocusOut);
    return () => {
      document.removeEventListener("focusin", handleFocusIn);
      document.removeEventListener("focusout", handleFocusOut);
      setMobileEditing(false);
    };
  }, [setMobileEditing]);

  // Some mobile browsers only shrink the visual viewport for the keyboard.
  // Native WebViews that already resized need no additional keyboard inset.
  React.useLayoutEffect(() => {
    const shell = shellRef.current;
    const viewport = window.visualViewport;
    if (!mobileEditing || !shell || !viewport) return;
    const fitKeyboard = () => {
      const bottom = viewport.offsetTop + viewport.height;
      const covered = viewport.scale === 1 && bottom < window.innerHeight;
      shell.style.maxHeight = covered ? `${bottom}px` : "";
      shell.style.paddingBottom = covered ? "" : "env(safe-area-inset-bottom)";
    };
    fitKeyboard();
    viewport.addEventListener("resize", fitKeyboard);
    viewport.addEventListener("scroll", fitKeyboard);
    return () => {
      viewport.removeEventListener("resize", fitKeyboard);
      viewport.removeEventListener("scroll", fitKeyboard);
      shell.style.maxHeight = "";
      shell.style.paddingBottom = "";
    };
  }, [mobileEditing]);

  return (
    <div ref={shellRef} className="flex h-full w-full flex-col overflow-hidden bg-[var(--cn-bg-app)]">
      {/* Workspace accent bar */}
      <div
        className="h-[2.5px] w-full shrink-0"
        style={{ background: activeWorkspace?.accent_color || "var(--cn-accent)" }}
      />

      {/* Mobile Top Bar */}
      <header className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-[var(--cn-border)] bg-[var(--cn-bg-sidebar)] px-2.5">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <IconButton
            label="打开导航抽屉"
            size="md"
            onClick={() => setMobileDrawerOpen(true)}
          >
            <Menu size={19} />
          </IconButton>

          <button type="button" aria-label="返回工作台" onClick={() => useTabsStore.getState().openHome()}>
            <CloudNotesLogo size={32} alt="CloudNotes" />
          </button>
          <div className="min-w-0 flex-1">
            <div className="truncate text-[10px] text-[var(--cn-text-muted)]">
              {activeWorkspace?.name || "CloudNotes"}
            </div>
            <div className="truncate text-sm font-semibold text-[var(--cn-text-primary)]">
              {activeTab ? `${activeTab.icon || "📄"} ${activeTab.title}` : "工作台"}
            </div>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-1">
          <OfflineIndicator compact />
          <IconButton
            label="检查器"
            size="md"
            active={inspectorOpen}
            onClick={() => setInspectorOpen(!inspectorOpen)}
          >
            <PanelRight size={18} />
          </IconButton>
          <IconButton
            label="立即锁定"
            size="md"
            variant="danger"
            onClick={() => void lock(immediateDeep)}
          >
            <Lock size={18} />
          </IconButton>
        </div>
      </header>

      {/* Main Content Area */}
      <main className="min-h-0 flex-1 overflow-hidden">
        <PaneView
          workspaceId={activeWorkspaceId}
          pageId={activeTab?.pageId ?? null}
          pane="left"
          isMobile={true}
        />
      </main>

      {/* Bottom Navigation Bar (auto-hidden while editing) */}
      {!mobileEditing && (
        <nav className="grid h-14 shrink-0 grid-cols-5 border-t border-[var(--cn-border)] bg-[var(--cn-bg-sidebar)] px-1 pb-[env(safe-area-inset-bottom)]">
          <button
            type="button"
            onClick={() => setMobileDrawerOpen(true)}
            className="flex flex-col items-center justify-center gap-0.5 text-[11px] text-[var(--cn-text-secondary)] active:text-[var(--cn-accent)]"
          >
            <FolderTree size={18} />
            <span>文档树</span>
          </button>

          <button
            type="button"
            onClick={() => setCommandPaletteOpen(true)}
            className="flex flex-col items-center justify-center gap-0.5 text-[11px] text-[var(--cn-text-secondary)] active:text-[var(--cn-accent)]"
          >
            <Search size={18} />
            <span>搜索</span>
          </button>

          <button
            type="button"
            onClick={() => setQuickCaptureOpen(true)}
            className="flex flex-col items-center justify-center gap-0.5 text-[11px] font-semibold text-[var(--cn-accent)]"
          >
            <PlusCircle size={22} />
            <span>速记</span>
          </button>

          <button
            type="button"
            onClick={() => setMobileRecentOpen(true)}
            className="flex flex-col items-center justify-center gap-0.5 text-[11px] text-[var(--cn-text-secondary)] active:text-[var(--cn-accent)]"
          >
            <Clock size={18} />
            <span>最近</span>
          </button>

          <button
            type="button"
            onClick={() => openSettings("security")}
            className="flex flex-col items-center justify-center gap-0.5 text-[11px] text-[var(--cn-text-secondary)] active:text-[var(--cn-accent)]"
          >
            <Settings size={18} />
            <span>设置</span>
          </button>
        </nav>
      )}

      {/* Keep the tree and its scroll position while reading. Changing workspace
          or locking the app discards the previous workspace's drawer. */}
      <React.Activity key={activeWorkspaceId} mode={mobileDrawerOpen ? "visible" : "hidden"}>
        <div
          className="fixed inset-0 z-50 flex bg-[var(--cn-bg-overlay)] backdrop-blur-xs"
          onClick={() => setMobileDrawerOpen(false)}
        >
          <div
            className="relative h-full w-[82vw] max-w-xs shadow-2xl"
            onClick={(e) => e.stopPropagation()}
          >
            <Sidebar onSelectPageAfter={() => setMobileDrawerOpen(false)} />
            <button
              type="button"
              aria-label="关闭抽屉"
              onClick={() => setMobileDrawerOpen(false)}
              className="absolute top-2.5 right-2.5 flex h-7 w-7 items-center justify-center rounded-full bg-[var(--cn-bg-elevated)] text-[var(--cn-text-secondary)]"
            >
              <X size={15} />
            </button>
          </div>
        </div>
      </React.Activity>

      {/* Slide-over Right Inspector Sheet */}
      {inspectorOpen && (
        <div
          className="fixed inset-0 z-50 flex justify-end bg-[var(--cn-bg-overlay)] backdrop-blur-xs"
          onClick={() => setInspectorOpen(false)}
        >
          <div
            className="h-full w-[82vw] max-w-xs shadow-2xl"
            onClick={(e) => e.stopPropagation()}
          >
            <RightInspector onClose={() => setInspectorOpen(false)} />
          </div>
        </div>
      )}

      {/* Recent Pages Modal */}
      <Modal
        open={mobileRecentOpen}
        onClose={() => setMobileRecentOpen(false)}
        title="最近访问"
        size="sm"
      >
        {recentPages.length === 0 ? (
          <div className="py-8 text-center text-xs text-[var(--cn-text-muted)]">
            暂无最近访问记录
          </div>
        ) : (
          <div className="divide-y divide-[var(--cn-border)]">
            {recentPages.map((node) => (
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
                  setMobileRecentOpen(false);
                }}
                className="flex w-full items-center justify-between gap-3 py-2.5 text-left"
              >
                <span className="flex min-w-0 items-center gap-2 text-sm text-[var(--cn-text-primary)]">
                  <span>
                    {node.icon ||
                      (node.node_type === "folder"
                        ? "📁"
                        : node.node_type === "database"
                          ? "🗂️"
                          : "📄")}
                  </span>
                  <span className="truncate">{node.title}</span>
                </span>
                <span className="shrink-0 text-[11px] text-[var(--cn-text-muted)]">
                  {formatDateTime(node.updated_at).slice(5)}
                </span>
              </button>
            ))}
          </div>
        )}
      </Modal>
    </div>
  );
}
