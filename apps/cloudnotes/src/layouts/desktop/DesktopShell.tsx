import { IconButton } from "@cloudnotes/ui";
import { X } from "lucide-react";
import React, { useMemo, useRef } from "react";
import { PaneView } from "@/features/workspace/PaneView";
import { RightInspector } from "@/layouts/desktop/RightInspector";
import { Sidebar } from "@/layouts/desktop/Sidebar";
import { TopTabBar } from "@/layouts/desktop/TopTabBar";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export function DesktopShell() {
  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const pageTree = useWorkspaceStore((s) => s.pageTree);

  const tabs = useTabsStore((s) => s.tabs);
  const activeTabId = useTabsStore((s) => s.activeTabId);
  const splitPageId = useTabsStore((s) => s.splitPageId);
  const activePane = useTabsStore((s) => s.activePane);
  const closeSplit = useTabsStore((s) => s.closeSplit);

  const sidebarOpen = useUiStore((s) => s.sidebarOpen);
  const sidebarWidth = useUiStore((s) => s.sidebarWidth);
  const setSidebarWidth = useUiStore((s) => s.setSidebarWidth);
  const inspectorOpen = useUiStore((s) => s.inspectorOpen);
  const setInspectorOpen = useUiStore((s) => s.setInspectorOpen);

  const resizingRef = useRef(false);

  const activeTab = useMemo(
    () => tabs.find((t) => t.id === activeTabId) ?? null,
    [tabs, activeTabId],
  );

  const splitNode = useMemo(
    () => (splitPageId ? pageTree.find((n) => n.id === splitPageId) ?? null : null),
    [pageTree, splitPageId],
  );

  const handleResizeStart = (e: React.MouseEvent) => {
    e.preventDefault();
    resizingRef.current = true;
    const onMove = (ev: MouseEvent) => {
      if (!resizingRef.current) return;
      setSidebarWidth(ev.clientX);
    };
    const onUp = () => {
      resizingRef.current = false;
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  return (
    <div className="flex h-full w-full flex-col overflow-hidden bg-[var(--cn-bg-app)]">
      <TopTabBar />

      <div className="flex min-h-0 flex-1 overflow-hidden">
        {/* Left Collapsible & Resizable Sidebar */}
        {sidebarOpen && (
          <div
            style={{ width: sidebarWidth }}
            className="relative h-full shrink-0"
          >
            <Sidebar />
            <div
              role="separator"
              aria-orientation="vertical"
              onMouseDown={handleResizeStart}
              className="absolute top-0 right-0 z-10 h-full w-1 cursor-col-resize hover:bg-[var(--cn-accent)]"
            />
          </div>
        )}

        {/* Main Workspace Area (Single or Split Pane) */}
        <main className="flex min-w-0 flex-1 overflow-hidden">
          <div
            className={`min-w-0 flex-1 overflow-hidden ${
              splitPageId && activePane === "left"
                ? "ring-1 ring-inset ring-[var(--cn-accent-soft)]"
                : ""
            }`}
          >
            <PaneView
              workspaceId={activeWorkspaceId}
              pageId={activeTab?.pageId ?? null}
              pane="left"
              isMobile={false}
            />
          </div>

          {splitPageId && (
            <div
              className={`flex min-w-0 flex-1 flex-col overflow-hidden border-l border-[var(--cn-border)] ${
                activePane === "right"
                  ? "ring-1 ring-inset ring-[var(--cn-accent-soft)]"
                  : ""
              }`}
            >
              <div className="flex h-8 shrink-0 items-center justify-between border-b border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] px-3 text-xs">
                <span className="flex min-w-0 items-center gap-1.5 font-medium text-[var(--cn-text-primary)]">
                  <span>{splitNode?.icon || "📄"}</span>
                  <span className="truncate">
                    分屏对比：{splitNode?.title || "文档"}
                  </span>
                </span>
                <IconButton label="关闭分屏" size="xs" onClick={closeSplit}>
                  <X size={13} />
                </IconButton>
              </div>
              <div className="min-h-0 flex-1 overflow-hidden">
                <PaneView
                  workspaceId={activeWorkspaceId}
                  pageId={splitPageId}
                  pane="right"
                  isMobile={false}
                />
              </div>
            </div>
          )}
        </main>

        {/* Right Collapsible Inspector */}
        {inspectorOpen && (
          <div className="h-full w-72 shrink-0">
            <RightInspector onClose={() => setInspectorOpen(false)} />
          </div>
        )}
      </div>
    </div>
  );
}
