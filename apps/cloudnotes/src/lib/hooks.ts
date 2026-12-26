import { useEffect, useLayoutEffect } from "react";
import { applyTheme } from "@cloudnotes/ui";
import { useSecurityStore } from "@/stores/securityStore";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

/**
 * Syncs `uiStore.isMobile` reactively with `< 768px` viewport width.
 */
export function useResponsiveMobile(): boolean {
  const isMobile = useUiStore((s) => s.isMobile);
  const setIsMobile = useUiStore((s) => s.setIsMobile);

  useEffect(() => {
    if (typeof window === "undefined") return;
    const mq = window.matchMedia("(max-width: 767px)");
    const update = () => setIsMobile(mq.matches);
    update();
    mq.addEventListener("change", update);
    return () => mq.removeEventListener("change", update);
  }, [setIsMobile]);

  return isMobile;
}

/**
 * Applies persisted theme and tracks system prefers-color-scheme when theme === 'system'.
 */
export function useThemeSync(): void {
  const theme = useUiStore((s) => s.theme);

  useLayoutEffect(() => {
    applyTheme(theme);
    if (theme !== "system" || typeof window === "undefined") return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const listener = () => applyTheme("system");
    mq.addEventListener("change", listener);
    return () => mq.removeEventListener("change", listener);
  }, [theme]);
}

/**
 * Registers global desktop keyboard shortcuts when unlocked:
 * - Ctrl+Shift+L : Lock client
 * - Ctrl+Shift+N : Quick Capture
 * - Ctrl+K / Ctrl+P : Command Palette
 * - Ctrl+1..9 : Switch Tab
 * - Ctrl+T : New Page Tab
 * - Ctrl+W : Close Active Tab
 * - Ctrl+\ : Toggle Split View
 * - Ctrl+B : Toggle Left Sidebar
 */
export function useGlobalShortcuts(enabled: boolean): void {
  useEffect(() => {
    if (!enabled) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      const mod = e.ctrlKey || e.metaKey;
      if (!mod) return;

      const key = e.key.toLowerCase();

      // Ctrl+Shift+L -> instant lock
      if (e.shiftKey && key === "l") {
        e.preventDefault();
        const deep = useSecurityStore.getState().status?.policy.immediate_deep_lock ?? false;
        void useSecurityStore.getState().lock(deep);
        return;
      }

      // Ctrl+Shift+N -> quick capture
      if (e.shiftKey && key === "n") {
        e.preventDefault();
        useUiStore.getState().setQuickCaptureOpen(true);
        return;
      }

      // Ctrl+K or Ctrl+P -> command palette
      if (!e.shiftKey && (key === "k" || key === "p")) {
        e.preventDefault();
        const cur = useUiStore.getState().commandPaletteOpen;
        useUiStore.getState().setCommandPaletteOpen(!cur);
        return;
      }

      // Ctrl+\ -> toggle split view
      if (!e.shiftKey && (e.key === "\\" || e.code === "Backslash")) {
        e.preventDefault();
        useTabsStore.getState().toggleSplit();
        return;
      }

      // Ctrl+B -> toggle left sidebar (only when NOT editing rich text where Ctrl+B is Bold!)
      if (!e.shiftKey && key === "b") {
        const activeEl = document.activeElement as HTMLElement | null;
        const inEditor = Boolean(activeEl?.closest(".ProseMirror") || activeEl?.isContentEditable);
        if (!inEditor) {
          e.preventDefault();
          useUiStore.getState().toggleSidebar();
          return;
        }
      }

      // Ctrl+T -> create and open new document tab
      if (!e.shiftKey && key === "t") {
        e.preventDefault();
        const wsId = useWorkspaceStore.getState().activeWorkspaceId;
        if (wsId) {
          void useWorkspaceStore
            .getState()
            .createPage({
              workspace_id: wsId,
              node_type: "document",
              title: "无标题文档",
            })
            .then((page) => {
              useTabsStore.getState().openPage({
                workspaceId: wsId,
                pageId: page.id,
                title: page.title,
                icon: page.icon,
              });
            });
        }
        return;
      }

      // Ctrl+W -> close active tab
      if (!e.shiftKey && key === "w") {
        const activeTabId = useTabsStore.getState().activeTabId;
        if (activeTabId) {
          e.preventDefault();
          useTabsStore.getState().closeTab(activeTabId);
        }
        return;
      }

      // Ctrl+1..9 -> switch tab
      if (!e.shiftKey && key >= "1" && key <= "9") {
        const idx = Number(key) - 1;
        const tabs = useTabsStore.getState().tabs;
        if (idx < tabs.length) {
          e.preventDefault();
          useTabsStore.getState().activateTabByIndex(idx);
        }
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [enabled]);
}
