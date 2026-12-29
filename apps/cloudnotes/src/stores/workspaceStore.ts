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
  listPageTags,
  changePageTag as ipcChangePageTag,
  listTrash,
  listWorkspaces,
  movePage as ipcMovePage,
  purgeTrash as ipcPurgeTrash,
  restorePage as ipcRestorePage,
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
  remoteRevision: number;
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
  recordPageTime: (workspaceId: string, pageId: string, updatedAt: number) => void;
  trashPage: (workspaceId: string, pageId: string) => Promise<string[]>;
  restorePage: (workspaceId: string, pageId: string) => Promise<string[]>;
  purgeTrash: (workspaceId: string, pageIds?: string[] | null) => Promise<number>;

  loadTags: (workspaceId?: string) => Promise<TagItem[]>;
  upsertTag: (workspaceId: string, name: string, color: string, id?: string | null) => Promise<TagItem>;
  changePageTag: (workspaceId: string, pageId: string, tagId: string, assigned: boolean) => Promise<TagItem[]>;

  loadSyncStatus: (workspaceId?: string) => Promise<SyncStatus | null>;
  triggerSync: (workspaceId?: string) => Promise<SyncReport>;
  handleSyncProgressEvent: (event: SyncProgressEvent) => void;

  /** Wipes all decrypted metadata from memory immediately upon lock. */
  clearAllDecryptedState: () => void;
}

let workspaceRequest = 0;
let tagsRequest = 0;
let treeRequest = 0;
let trashRequest = 0;
let statusRequest = 0;

export const useWorkspaceStore = create<WorkspaceStoreState>((set, get) => ({
  workspaces: [],
  activeWorkspaceId: null,
  pageTree: [],
  trash: [],
  tags: [],
  pageTagsMap: {},
  syncStatus: null,
  remoteRevision: 0,
  syncProgressMessage: null,
  loadingWorkspaces: false,
  loadingTree: false,
  syncing: false,

  loadWorkspaces: async (preferredWorkspaceId) => {
    const request = ++workspaceRequest;
    set({ loadingWorkspaces: true });
    try {
      const list = await listWorkspaces();
      if (request !== workspaceRequest) return list;
      const currentId = preferredWorkspaceId ?? get().activeWorkspaceId;
      const validCurrent = list.find((w) => w.id === currentId && !w.is_locked);
      const fallback = list.find((w) => !w.is_locked) ?? list[0] ?? null;
      const nextActiveId = validCurrent?.id ?? fallback?.id ?? null;

      set({
        workspaces: list,
        activeWorkspaceId: nextActiveId,
        ...(nextActiveId !== get().activeWorkspaceId ? { pageTree: [], trash: [], tags: [], pageTagsMap: {}, syncStatus: null } : {}),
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
    const request = ++workspaceRequest;
    await flushAllEditors();
    if (request !== workspaceRequest) {
      const cached = get().workspaces.find(w => w.id === workspaceId);
      if (cached) return cached;
      throw new Error("工作空间切换已取消");
    }
    const ws = await ipcSwitchWorkspace(workspaceId);
    if (request !== workspaceRequest) return ws;
    set((state) => ({
      activeWorkspaceId: ws.id,
      loadingWorkspaces: false,
      workspaces: (state.workspaces.some((w) => w.id === ws.id) ? state.workspaces : [...state.workspaces, ws])
        .map((w) => w.id === ws.id ? ws : w.key_mode !== "independent_password" ? w : {
          ...w, is_locked: true, name: `高密空间 (${w.id.slice(0, 6)})`,
          icon: "🔒", accent_color: "#64748b",
        }),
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
    const request = targetWsId === get().activeWorkspaceId ? ++treeRequest : -1;
    if (request > 0) set({ loadingTree: true });
    try {
      const nodes = await getPageTree(targetWsId);
      if (request === treeRequest && get().activeWorkspaceId === targetWsId) set({ pageTree: nodes });
      return nodes;
    } finally {
      if (request === treeRequest) set({ loadingTree: false });
    }
  },

  loadTrash: async (workspaceId) => {
    const targetWsId = workspaceId ?? get().activeWorkspaceId;
    if (!targetWsId) return [];
    const request = targetWsId === get().activeWorkspaceId ? ++trashRequest : -1;
    const items = await listTrash(targetWsId);
    if (request === trashRequest && get().activeWorkspaceId === targetWsId) {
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
              updated_at: Math.max(n.updated_at, meta.updated_at),
            }
          : n,
      ),
    }));
    return meta;
  },

  recordPageTime: (workspaceId, pageId, updatedAt) => {
    const { activeWorkspaceId, pageTree } = get();
    if (activeWorkspaceId !== workspaceId) return;
    const index = pageTree.findIndex((page) => page.id === pageId);
    if (index < 0 || pageTree[index].updated_at >= updatedAt) return;
    const next = pageTree.slice();
    next[index] = { ...next[index], updated_at: updatedAt };
    set({ pageTree: next });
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
    const request = targetWsId === get().activeWorkspaceId ? ++tagsRequest : -1;
    const [tags, pageTagsMap] = await Promise.all([listTags(targetWsId), listPageTags(targetWsId)]);
    if (request === tagsRequest && get().activeWorkspaceId === targetWsId) {
      set({ tags, pageTagsMap });
    }
    return tags;
  },

  upsertTag: async (workspaceId, name, color, id) => {
    const tag = await ipcUpsertTag(workspaceId, name, color, id);
    await get().loadTags(workspaceId);
    return tag;
  },

  changePageTag: async (workspaceId, pageId, tagId, assigned) => {
    const result = await ipcChangePageTag(workspaceId, pageId, tagId, assigned);
    if (get().activeWorkspaceId === workspaceId) {
      await get().loadTags(workspaceId);
    }
    return result;
  },

  loadSyncStatus: async (workspaceId) => {
    if (!isTauriRuntime()) return null;
    const targetWsId = workspaceId ?? get().activeWorkspaceId;
    if (!targetWsId) return null;
    try {
      const request = targetWsId === get().activeWorkspaceId ? ++statusRequest : -1;
      const status = await getSyncStatus(targetWsId);
      if (request === statusRequest && get().activeWorkspaceId === targetWsId) {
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
        get().loadTags(targetWsId),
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
        remoteRevision: state.remoteRevision + (event.pulled_ops > 0 ? 1 : 0),
        syncing: event.state === "pushing" || event.state === "pulling",
        syncProgressMessage: event.message || null,
        syncStatus: state.syncStatus
          ? { ...state.syncStatus, state: event.state }
          : state.syncStatus,
      };
    });
  },

  clearAllDecryptedState: () => {
    workspaceRequest++;
    tagsRequest++;
    treeRequest++;
    trashRequest++;
    statusRequest++;
    set({
      workspaces: [],
      activeWorkspaceId: null,
      pageTree: [],
      trash: [],
      tags: [],
      pageTagsMap: {},
      syncStatus: null,
      remoteRevision: 0,
      syncProgressMessage: null,
      loadingWorkspaces: false,
      loadingTree: false,
      syncing: false,
    });
  },
}));
