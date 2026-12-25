import type {
  CreatePageInput,
  CreateWorkspaceInput,
  MovePageInput,
  PageMeta,
  PageNode,
  SyncReport,
  SyncStatus,
  UpdatePageMetaInput,
  UpdateWorkspaceInput,
  WorkspaceSummary,
} from "@cloudnotes/shared-types";
import { create } from "zustand";
import { flushAllEditors } from "@/lib/editorRegistry";
import {
  createPage as ipcCreatePage,
  createWorkspace as ipcCreateWorkspace,
  getPageTree,
  getSyncStatus,
  isTauriRuntime,
  listTags,
  listTrash,
  listWorkspaces,
  movePage as ipcMovePage,
  purgeTrash as ipcPurgeTrash,
  restorePage as ipcRestorePage,
  setPageTags as ipcSetPageTags,
  switchWorkspace as ipcSwitchWorkspace,
  trashPage as ipcTrashPage,
  triggerSync as ipcTriggerSync,
  unlockIndependentWorkspace,
  updatePageMeta as ipcUpdatePageMeta,
  updateWorkspace as ipcUpdateWorkspace,
  upsertTag as ipcUpsertTag,
  type SyncProgressEvent,
  type TagItem,
} from "@/lib/ipc";

interface WorkspaceStoreState {
  workspaces: WorkspaceSummary[];
  activeWorkspaceId: string | null;
  pageTree: PageNode[];
  trash: PageNode[];
  tags: TagItem[];
  pageTagsMap: Record<string, TagItem[]>;
  syncStatus: SyncStatus | null;
  syncProgressMessage: string | null;
  loadingWorkspaces: boolean;
  loadingTree: boolean;
  syncing: boolean;

  loadWorkspaces: (preferredWorkspaceId?: string | null) => Promise<WorkspaceSummary[]>;
  switchWorkspace: (workspaceId: string) => Promise<WorkspaceSummary>;
  createWorkspace: (input: CreateWorkspaceInput) => Promise<WorkspaceSummary>;
  updateWorkspace: (input: UpdateWorkspaceInput) => Promise<WorkspaceSummary>;
  unlockIndependent: (workspaceId: string, password: string) => Promise<WorkspaceSummary>;

  loadPageTree: (workspaceId?: string) => Promise<PageNode[]>;
  loadTrash: (workspaceId?: string) => Promise<PageNode[]>;
  createPage: (input: CreatePageInput) => Promise<PageMeta>;
  movePage: (input: MovePageInput) => Promise<PageMeta>;
  updatePageMeta: (input: UpdatePageMetaInput) => Promise<PageMeta>;
  trashPage: (workspaceId: string, pageId: string) => Promise<string[]>;
  restorePage: (workspaceId: string, pageId: string) => Promise<string[]>;
  purgeTrash: (workspaceId: string, pageIds?: string[] | null) => Promise<number>;

  loadTags: (workspaceId?: string) => Promise<TagItem[]>;
  upsertTag: (workspaceId: string, name: string, color: string, id?: string | null) => Promise<TagItem>;
  setPageTags: (workspaceId: string, pageId: string, tagIds: string[]) => Promise<TagItem[]>;

  loadSyncStatus: (workspaceId?: string) => Promise<SyncStatus | null>;
  triggerSync: (workspaceId?: string) => Promise<SyncReport>;
  handleSyncProgressEvent: (event: SyncProgressEvent) => void;

  /** Wipes all decrypted metadata from memory immediately upon lock. */
  clearAllDecryptedState: () => void;
}

export const useWorkspaceStore = create<WorkspaceStoreState>((set, get) => ({
  workspaces: [],
  activeWorkspaceId: null,
  pageTree: [],
  trash: [],
  tags: [],
  pageTagsMap: {},
  syncStatus: null,
  syncProgressMessage: null,
  loadingWorkspaces: false,
  loadingTree: false,
  syncing: false,

  loadWorkspaces: async (preferredWorkspaceId) => {
    set({ loadingWorkspaces: true });
    try {
      const list = await listWorkspaces();
      const currentId = preferredWorkspaceId ?? get().activeWorkspaceId;
      const validCurrent = list.find((w) => w.id === currentId && !w.is_locked);
      const fallback = list.find((w) => !w.is_locked) ?? list[0] ?? null;
      const nextActiveId = validCurrent?.id ?? fallback?.id ?? null;

      set({
        workspaces: list,
        activeWorkspaceId: nextActiveId,
        loadingWorkspaces: false,
      });

      if (nextActiveId) {
        const ws = list.find((w) => w.id === nextActiveId);
        if (ws && !ws.is_locked) {
          await Promise.allSettled([
            get().loadPageTree(nextActiveId),
            get().loadTrash(nextActiveId),
            get().loadTags(nextActiveId),
            get().loadSyncStatus(nextActiveId),
          ]);
        }
      }
      return list;
    } catch (err) {
      set({ loadingWorkspaces: false });
      throw err;
    }
  },

  switchWorkspace: async (workspaceId) => {
    await flushAllEditors();
    const ws = await ipcSwitchWorkspace(workspaceId);
    set((state) => ({
      activeWorkspaceId: ws.id,
      workspaces: state.workspaces.some((w) => w.id === ws.id)
        ? state.workspaces.map((w) => (w.id === ws.id ? ws : w))
        : [...state.workspaces, ws],
      pageTree: [],
      trash: [],
      tags: [],
      pageTagsMap: {},
      syncStatus: null,
    }));

    if (!ws.is_locked) {
      await Promise.allSettled([
        get().loadPageTree(ws.id),
        get().loadTrash(ws.id),
        get().loadTags(ws.id),
        get().loadSyncStatus(ws.id),
      ]);
    }
    return ws;
  },

  createWorkspace: async (input) => {
    const ws = await ipcCreateWorkspace(input);
    set((state) => ({
      workspaces: [...state.workspaces, ws],
    }));
    await get().switchWorkspace(ws.id);
    return ws;
  },

  updateWorkspace: async (input) => {
    const ws = await ipcUpdateWorkspace(input);
    set((state) => ({
      workspaces: state.workspaces.map((w) => (w.id === ws.id ? ws : w)),
    }));
    return ws;
  },

  unlockIndependent: async (workspaceId, password) => {
    const ws = await unlockIndependentWorkspace(workspaceId, password);
    set((state) => ({
      workspaces: state.workspaces.map((w) => (w.id === ws.id ? ws : w)),
    }));
    await get().switchWorkspace(ws.id);
    return ws;
  },

  loadPageTree: async (workspaceId) => {
    const targetWsId = workspaceId ?? get().activeWorkspaceId;
    if (!targetWsId) return [];
    set({ loadingTree: true });
    try {
      const nodes = await getPageTree(targetWsId);
      if (get().activeWorkspaceId === targetWsId) {
        set({ pageTree: nodes, loadingTree: false });
      } else {
        set({ loadingTree: false });
      }
      return nodes;
    } catch (err) {
      set({ loadingTree: false });
      throw err;
    }
  },

  loadTrash: async (workspaceId) => {
    const targetWsId = workspaceId ?? get().activeWorkspaceId;
    if (!targetWsId) return [];
    const items = await listTrash(targetWsId);
    if (get().activeWorkspaceId === targetWsId) {
      set({ trash: items });
    }
    return items;
  },

  createPage: async (input) => {
    const meta = await ipcCreatePage(input);
    await get().loadPageTree(input.workspace_id);
    return meta;
  },

  movePage: async (input) => {
    const meta = await ipcMovePage(input);
    await get().loadPageTree(input.workspace_id);
    return meta;
  },

  updatePageMeta: async (input) => {
    const meta = await ipcUpdatePageMeta(input);
    set((state) => ({
      pageTree: state.pageTree.map((n) =>
        n.id === meta.id
          ? {
              ...n,
              title: meta.title,
              icon: meta.icon,
              is_favorite: meta.is_favorite,
              is_template: meta.is_template,
              is_node_locked: meta.is_node_locked,
              updated_at: meta.updated_at,
            }
          : n,
      ),
    }));
    return meta;
  },

  trashPage: async (workspaceId, pageId) => {
    const affected = await ipcTrashPage(workspaceId, pageId);
    await Promise.allSettled([get().loadPageTree(workspaceId), get().loadTrash(workspaceId)]);
    return affected;
  },

  restorePage: async (workspaceId, pageId) => {
    const restored = await ipcRestorePage(workspaceId, pageId);
    await Promise.allSettled([get().loadPageTree(workspaceId), get().loadTrash(workspaceId)]);
    return restored;
  },

  purgeTrash: async (workspaceId, pageIds) => {
    const count = await ipcPurgeTrash(workspaceId, pageIds);
    await get().loadTrash(workspaceId);
    return count;
  },

  loadTags: async (workspaceId) => {
    const targetWsId = workspaceId ?? get().activeWorkspaceId;
    if (!targetWsId) return [];
    const tags = await listTags(targetWsId);
    if (get().activeWorkspaceId === targetWsId) {
      set({ tags });
    }
    return tags;
  },

  upsertTag: async (workspaceId, name, color, id) => {
    const tag = await ipcUpsertTag(workspaceId, name, color, id);
    await get().loadTags(workspaceId);
    return tag;
  },

  setPageTags: async (workspaceId, pageId, tagIds) => {
    const assigned = await ipcSetPageTags(workspaceId, pageId, tagIds);
    set((state) => ({
      pageTagsMap: {
        ...state.pageTagsMap,
        [pageId]: assigned,
      },
    }));
    return assigned;
  },

  loadSyncStatus: async (workspaceId) => {
    if (!isTauriRuntime()) return null;
    const targetWsId = workspaceId ?? get().activeWorkspaceId;
    if (!targetWsId) return null;
    try {
      const status = await getSyncStatus(targetWsId);
      if (get().activeWorkspaceId === targetWsId) {
        set({ syncStatus: status });
      }
      return status;
    } catch {
      return null;
    }
  },

  triggerSync: async (workspaceId) => {
    const targetWsId = workspaceId ?? get().activeWorkspaceId;
    if (!targetWsId) {
      throw new Error("未选择活动工作空间");
    }
    await flushAllEditors();
    set({ syncing: true });
    try {
      const report = await ipcTriggerSync(targetWsId);
      await Promise.allSettled([
        get().loadSyncStatus(targetWsId),
        get().loadPageTree(targetWsId),
      ]);
      set({ syncing: false, syncProgressMessage: null });
      return report;
    } catch (err) {
      set({ syncing: false });
      await get().loadSyncStatus(targetWsId);
      throw err;
    }
  },

  handleSyncProgressEvent: (event) => {
    set((state) => {
      const updatedWorkspaces = state.workspaces.map((ws) =>
        ws.id === event.workspace_id ? { ...ws, sync_state: event.state } : ws,
      );
      if (state.activeWorkspaceId !== event.workspace_id) {
        return { workspaces: updatedWorkspaces };
      }
      return {
        workspaces: updatedWorkspaces,
        syncing: event.state === "pushing" || event.state === "pulling",
        syncProgressMessage: event.message || null,
        syncStatus: state.syncStatus
          ? { ...state.syncStatus, state: event.state }
          : state.syncStatus,
      };
    });
  },

  clearAllDecryptedState: () => {
    set({
      workspaces: [],
      activeWorkspaceId: null,
      pageTree: [],
      trash: [],
      tags: [],
      pageTagsMap: {},
      syncStatus: null,
      syncProgressMessage: null,
      loadingWorkspaces: false,
      loadingTree: false,
      syncing: false,
    });
  },
}));
