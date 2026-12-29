import { create } from "zustand";
import { flushAllEditors } from "@/lib/editorRegistry";

export interface TabEntry {
  id: string;
  workspaceId: string;
  pageId: string;
  title: string;
  icon: string | null;
  pinned: boolean;
}

interface TabsStoreState {
  tabs: TabEntry[];
  activeTabId: string | null;
  splitPageId: string | null;
  activePane: "left" | "right";
  pendingFocusBlockId: string | null;
  recentPageIds: string[];
  openHome: () => void;

  openPage: (params: {
    workspaceId: string;
    pageId: string;
    title: string;
    icon?: string | null;
    blockId?: string | null;
    pane?: "left" | "right";
  }) => void;
  activateTab: (tabId: string) => void;
  activateTabByIndex: (index: number) => void;
  closeTab: (tabId: string) => void;
  closeOtherTabs: (tabId: string) => void;
  closeRightTabs: (tabId: string) => void;
  togglePinTab: (tabId: string) => void;
  openInSplit: (pageId: string) => void;
  closeSplit: () => void;
  toggleSplit: () => void;
  setActivePane: (pane: "left" | "right") => void;
  setPendingFocusBlockId: (blockId: string | null) => void;
  syncTabMeta: (pageId: string, patch: { title?: string; icon?: string | null }) => void;
  removeTabsForPages: (pageIds: string[]) => void;
  resetForWorkspace: (workspaceId: string) => void;
  clearAll: () => void;
}

function sortPinnedFirst(tabs: TabEntry[]): TabEntry[] {
  const pinned = tabs.filter((t) => t.pinned);
  const regular = tabs.filter((t) => !t.pinned);
  return [...pinned, ...regular];
}

export const useTabsStore = create<TabsStoreState>((set, get) => ({
  tabs: [],
  activeTabId: null,
  splitPageId: null,
  activePane: "left",
  pendingFocusBlockId: null,
  recentPageIds: [],

  openHome: () => {
    void flushAllEditors();
    set({ activeTabId: null, activePane: "left", splitPageId: null, pendingFocusBlockId: null });
  },

  openPage: ({ workspaceId, pageId, title, icon = null, blockId = null, pane }) => {
    void flushAllEditors();

    const state = get();
    const nextRecent = [pageId, ...state.recentPageIds.filter((id) => id !== pageId)].slice(0, 20);

    if (pane === "right") {
      set({
        splitPageId: pageId,
        activePane: "right",
        pendingFocusBlockId: blockId ?? null,
        recentPageIds: nextRecent,
      });
      return;
    }

    const existing = state.tabs.find(
      (t) => t.workspaceId === workspaceId && t.pageId === pageId,
    );
    if (existing) {
      set({
        activeTabId: existing.id,
        activePane: "left",
        pendingFocusBlockId: blockId ?? null,
        recentPageIds: nextRecent,
        tabs: state.tabs.map((t) =>
          t.id === existing.id ? { ...t, title, icon } : t,
        ),
      });
      return;
    }

    const id = `${workspaceId}:${pageId}`;
    const entry: TabEntry = {
      id,
      workspaceId,
      pageId,
      title: title || "无标题",
      icon,
      pinned: false,
    };

    set({
      tabs: sortPinnedFirst([...state.tabs, entry]),
      activeTabId: id,
      activePane: "left",
      pendingFocusBlockId: blockId ?? null,
      recentPageIds: nextRecent,
    });
  },

  activateTab: (tabId) => {
    void flushAllEditors();
    const tab = get().tabs.find((t) => t.id === tabId);
    if (!tab) return;
    set((state) => ({
      activeTabId: tab.id,
      activePane: "left",
      recentPageIds: [
        tab.pageId,
        ...state.recentPageIds.filter((id) => id !== tab.pageId),
      ].slice(0, 20),
    }));
  },

  activateTabByIndex: (index) => {
    const tabs = get().tabs;
    if (index < 0 || index >= tabs.length) return;
    get().activateTab(tabs[index].id);
  },

  closeTab: (tabId) => {
    void flushAllEditors();
    set((state) => {
      const idx = state.tabs.findIndex((t) => t.id === tabId);
      if (idx === -1) return state;
      const target = state.tabs[idx];
      if (target.pinned) return state;

      const nextTabs = state.tabs.filter((t) => t.id !== tabId);
      let nextActive = state.activeTabId;
      if (state.activeTabId === tabId) {
        const replacement = nextTabs[Math.min(idx, nextTabs.length - 1)] ?? null;
        nextActive = replacement?.id ?? null;
      }
      return {
        tabs: nextTabs,
        activeTabId: nextActive,
      };
    });
  },

  closeOtherTabs: (tabId) => {
    void flushAllEditors();
    set((state) => {
      const nextTabs = state.tabs.filter((t) => t.id === tabId || t.pinned);
      const exists = nextTabs.some((t) => t.id === state.activeTabId);
      return {
        tabs: nextTabs,
        activeTabId: exists ? state.activeTabId : tabId,
      };
    });
  },

  closeRightTabs: (tabId) => {
    void flushAllEditors();
    set((state) => {
      const idx = state.tabs.findIndex((t) => t.id === tabId);
      if (idx === -1) return state;
      const nextTabs = state.tabs.filter((t, i) => i <= idx || t.pinned);
      const exists = nextTabs.some((t) => t.id === state.activeTabId);
      return {
        tabs: nextTabs,
        activeTabId: exists ? state.activeTabId : tabId,
      };
    });
  },

  togglePinTab: (tabId) => {
    set((state) => ({
      tabs: sortPinnedFirst(
        state.tabs.map((t) => (t.id === tabId ? { ...t, pinned: !t.pinned } : t)),
      ),
    }));
  },

  openInSplit: (pageId) => {
    void flushAllEditors();
    set({
      splitPageId: pageId,
      activePane: "right",
    });
  },

  closeSplit: () => {
    void flushAllEditors();
    set({
      splitPageId: null,
      activePane: "left",
    });
  },

  toggleSplit: () => {
    const state = get();
    if (state.splitPageId) {
      state.closeSplit();
      return;
    }
    const activeTab = state.tabs.find((t) => t.id === state.activeTabId);
    const otherTab = state.tabs.find((t) => t.id !== state.activeTabId);
    const targetPageId = otherTab?.pageId ?? activeTab?.pageId ?? null;
    if (targetPageId) {
      state.openInSplit(targetPageId);
    }
  },

  setActivePane: (pane) => set({ activePane: pane }),

  setPendingFocusBlockId: (blockId) => set({ pendingFocusBlockId: blockId }),

  syncTabMeta: (pageId, patch) => {
    set((state) => ({
      tabs: state.tabs.map((t) =>
        t.pageId === pageId
          ? {
              ...t,
              title: patch.title !== undefined ? patch.title || "无标题" : t.title,
              icon: patch.icon !== undefined ? patch.icon : t.icon,
            }
          : t,
      ),
    }));
  },

  removeTabsForPages: (pageIds) => {
    if (pageIds.length === 0) return;
    const idSet = new Set(pageIds);
    set((state) => {
      const nextTabs = state.tabs.filter((t) => !idSet.has(t.pageId));
      const activeStillExists = nextTabs.some((t) => t.id === state.activeTabId);
      const splitRemoved = state.splitPageId !== null && idSet.has(state.splitPageId);
      return {
        tabs: nextTabs,
        activeTabId: !state.activeTabId || activeStillExists ? state.activeTabId : nextTabs[0]?.id ?? null,
        splitPageId: splitRemoved ? null : state.splitPageId,
        activePane: splitRemoved ? "left" : state.activePane,
        recentPageIds: state.recentPageIds.filter((id) => !idSet.has(id)),
      };
    });
  },

  resetForWorkspace: (workspaceId) => {
    set((state) => {
      const nextTabs = state.tabs.filter((t) => t.workspaceId === workspaceId);
      return {
        tabs: nextTabs,
        activeTabId: nextTabs[0]?.id ?? null,
        splitPageId: null,
        activePane: "left",
        pendingFocusBlockId: null,
        recentPageIds: [],
      };
    });
  },

  clearAll: () => {
    set({
      tabs: [],
      activeTabId: null,
      splitPageId: null,
      activePane: "left",
      pendingFocusBlockId: null,
      recentPageIds: [],
    });
  },
}));
