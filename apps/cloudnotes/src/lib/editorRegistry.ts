import type { BlockEditorHandle } from "@cloudnotes/editor";
import type { PageBlocksSyncedEvent } from "./ipc";

interface RegisteredEditor {
  key: string;
  pane: "left" | "right";
  workspaceId: string;
  pageId: string;
  handle: BlockEditorHandle;
}

const editorMap = new Map<string, RegisteredEditor>();
const syncListeners = new Set<(event: PageBlocksSyncedEvent) => void>();

export function registerEditor(entry: RegisteredEditor): () => void {
  editorMap.set(entry.key, entry);
  return () => {
    const existing = editorMap.get(entry.key);
    if (existing && existing.handle === entry.handle) {
      editorMap.delete(entry.key);
    }
  };
}

/**
 * Flushes every currently mounted BlockEditor instance sequentially/concurrently.
 * Called on tab switch, window blur, workspace switch, and BEFORE `lock_client`.
 */
export async function flushAllEditors(strict = false): Promise<void> {
  const handles = Array.from(editorMap.values()).map((entry) => entry.handle);
  if (handles.length === 0) return;
  const saving = handles.map((h) => h.flushNow());
  if (strict) await Promise.all(saving);
  else await Promise.allSettled(saving);
}

export function refreshSyncedEditors(workspaceId: string) {
  const pages = new Set([...editorMap.values()]
    .filter(editor => editor.workspaceId === workspaceId).map(editor => editor.pageId));
  for (const page_id of pages) {
    emitPageBlocksSynced({ workspace_id: workspaceId, page_id, hlc: "", updated_block_ids: [], source: "cloud" });
  }
}

export function focusBlockInPane(
  pageId: string,
  blockId: string,
  preferredPane?: "left" | "right",
): boolean {
  const entries = Array.from(editorMap.values()).filter((e) => e.pageId === pageId);
  if (entries.length === 0) return false;
  const target =
    (preferredPane ? entries.find((e) => e.pane === preferredPane) : undefined) ?? entries[0];
  target.handle.focusBlock(blockId);
  return true;
}

export function subscribePageBlocksSynced(
  listener: (event: PageBlocksSyncedEvent) => void,
): () => void {
  syncListeners.add(listener);
  return () => {
    syncListeners.delete(listener);
  };
}

export function emitPageBlocksSynced(event: PageBlocksSyncedEvent): void {
  for (const listener of syncListeners) {
    try {
      listener(event);
    } catch {
      // Ignore individual subscriber errors
    }
  }
}
