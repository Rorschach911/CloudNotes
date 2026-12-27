import type { ThemeMode, TocHeadingItem } from "@cloudnotes/shared-types";
import { applyTheme, THEME_OPTIONS } from "@cloudnotes/ui";
import { create } from "zustand";

export type InspectorTab = "toc" | "backlinks" | "info";
export type SettingsTab = "security" | "account" | "sync" | "mcp" | "port" | "appearance";

const THEME_STORAGE_KEY = "cloudnotes.theme.v1";

function loadInitialTheme(): ThemeMode {
  if (typeof window === "undefined") return "light";
  try {
    const saved = window.localStorage.getItem(THEME_STORAGE_KEY);
    return THEME_OPTIONS.find(({ mode }) => mode === saved)?.mode ?? "light";
  } catch {
    return "light";
  }
}

function detectInitialMobile(): boolean {
  if (typeof window === "undefined") return false;
  return window.innerWidth < 768;
}

export interface WordStats {
  words: number;
  chars: number;
  blocks: number;
}

interface UiStoreState {
  theme: ThemeMode;
  sidebarOpen: boolean;
  sidebarWidth: number;
  inspectorOpen: boolean;
  inspectorTab: InspectorTab;
  commandPaletteOpen: boolean;
  libraryOpen: boolean;
  setLibraryOpen: (open: boolean) => void;
  settingsOpen: boolean;
  settingsTab: SettingsTab;
  quickCaptureOpen: boolean;
  trashOpen: boolean;
  createWorkspaceOpen: boolean;
  unlockWorkspaceModalId: string | null;
  mobileDrawerOpen: boolean;
  mobileRecentOpen: boolean;
  mobileEditing: boolean;
  isMobile: boolean;

  activeTocHeadings: TocHeadingItem[];
  activeWordStats: WordStats;

  setTheme: (theme: ThemeMode) => void;
  toggleSidebar: () => void;
  setSidebarOpen: (open: boolean) => void;
  setSidebarWidth: (width: number) => void;
  toggleInspector: () => void;
  setInspectorOpen: (open: boolean) => void;
  setInspectorTab: (tab: InspectorTab) => void;
  setCommandPaletteOpen: (open: boolean) => void;
  openSettings: (tab?: SettingsTab) => void;
  setSettingsOpen: (open: boolean) => void;
  setSettingsTab: (tab: SettingsTab) => void;
  setQuickCaptureOpen: (open: boolean) => void;
  setTrashOpen: (open: boolean) => void;
  setCreateWorkspaceOpen: (open: boolean) => void;
  setUnlockWorkspaceModalId: (workspaceId: string | null) => void;
  setMobileDrawerOpen: (open: boolean) => void;
  setMobileRecentOpen: (open: boolean) => void;
  setMobileEditing: (editing: boolean) => void;
  setIsMobile: (isMobile: boolean) => void;
  setActiveTocHeadings: (headings: TocHeadingItem[]) => void;
  setActiveWordStats: (stats: WordStats) => void;
  closeAllModals: () => void;
}

export const useUiStore = create<UiStoreState>((set) => ({
  theme: loadInitialTheme(),
  sidebarOpen: true,
  sidebarWidth: 264,
  inspectorOpen: false,
  inspectorTab: "toc",
  commandPaletteOpen: false,
  libraryOpen: false,
  setLibraryOpen: (libraryOpen) => set({ libraryOpen }),
  settingsOpen: false,
  settingsTab: "security",
  quickCaptureOpen: false,
  trashOpen: false,
  createWorkspaceOpen: false,
  unlockWorkspaceModalId: null,
  mobileDrawerOpen: false,
  mobileRecentOpen: false,
  mobileEditing: false,
  isMobile: detectInitialMobile(),

  activeTocHeadings: [],
  activeWordStats: { words: 0, chars: 0, blocks: 0 },

  setTheme: (theme) => {
    if (typeof window !== "undefined") {
      try {
        window.localStorage.setItem(THEME_STORAGE_KEY, theme);
      } catch {
        // Storage can be disabled in a private window. Still apply this selection.
      }
    }
    applyTheme(theme);
    set({ theme });
  },

  toggleSidebar: () => set((s) => ({ sidebarOpen: !s.sidebarOpen })),
  setSidebarOpen: (open) => set({ sidebarOpen: open }),
  setSidebarWidth: (width) =>
    set({ sidebarWidth: Math.max(210, Math.min(420, Math.round(width))) }),

  toggleInspector: () => set((s) => ({ inspectorOpen: !s.inspectorOpen })),
  setInspectorOpen: (open) => set({ inspectorOpen: open }),
  setInspectorTab: (tab) => set({ inspectorTab: tab, inspectorOpen: true }),

  setCommandPaletteOpen: (open) => set({ commandPaletteOpen: open }),
  openSettings: (tab) =>
    set((s) => ({
      settingsOpen: true,
      settingsTab: tab ?? s.settingsTab,
    })),
  setSettingsOpen: (open) => set({ settingsOpen: open }),
  setSettingsTab: (tab) => set({ settingsTab: tab }),
  setQuickCaptureOpen: (open) => set({ quickCaptureOpen: open }),
  setTrashOpen: (open) => set({ trashOpen: open }),
  setCreateWorkspaceOpen: (open) => set({ createWorkspaceOpen: open }),
  setUnlockWorkspaceModalId: (workspaceId) => set({ unlockWorkspaceModalId: workspaceId }),
  setMobileDrawerOpen: (open) => set({ mobileDrawerOpen: open }),
  setMobileRecentOpen: (open) => set({ mobileRecentOpen: open }),
  setMobileEditing: (editing) => set({ mobileEditing: editing }),
  setIsMobile: (isMobile) => set({ isMobile }),

  setActiveTocHeadings: (headings) => set({ activeTocHeadings: headings }),
  setActiveWordStats: (stats) => set({ activeWordStats: stats }),

  closeAllModals: () =>
    set({
      commandPaletteOpen: false,
      libraryOpen: false,
      settingsOpen: false,
      quickCaptureOpen: false,
      trashOpen: false,
      createWorkspaceOpen: false,
      unlockWorkspaceModalId: null,
      mobileDrawerOpen: false,
      mobileRecentOpen: false,
    }),
}));
