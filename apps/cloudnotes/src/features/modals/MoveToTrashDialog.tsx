import type { PageNode } from "@cloudnotes/shared-types";
import { Button, Modal, useToast } from "@cloudnotes/ui";
import { useState } from "react";
import { flushAllEditors } from "@/lib/editorRegistry";
import { formatAppError } from "@/lib/ipc";
import { useTabsStore } from "@/stores/tabsStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export async function moveToTrash(workspaceId: string, pageId: string) {
  // A descendant may still have pending edits in the other pane.
  await flushAllEditors(true);
  const workspace = useWorkspaceStore.getState();
  if (workspace.activeWorkspaceId !== workspaceId) return false;
  const affected = await workspace.trashPage(workspaceId, pageId);
  if (useWorkspaceStore.getState().activeWorkspaceId !== workspaceId) return false;
  useTabsStore.getState().removeTabsForPages(affected.length ? affected : [pageId]);
  return true;
}

interface MoveToTrashDialogProps {
  workspaceId: string;
  page: Pick<PageNode, "id" | "title">;
  onClose: () => void;
}

export function MoveToTrashDialog({ workspaceId, page, onClose }: MoveToTrashDialogProps) {
  const { pushToast } = useToast();
  const [busy, setBusy] = useState(false);
  const confirm = async () => {
    if (busy) return;
    setBusy(true);
    try {
      if (await moveToTrash(workspaceId, page.id)) {
        pushToast({ title: "已移至回收站", variant: "info" });
      }
      onClose();
    } catch (err) {
      pushToast({ title: "移至回收站失败", description: formatAppError(err), variant: "error" });
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal open size="sm" title="移至回收站" onClose={() => { if (!busy) onClose(); }}
      footer={<>
        <Button disabled={busy} onClick={onClose}>取消</Button>
        <Button variant="danger" loading={busy} onClick={() => void confirm()}>移至回收站</Button>
      </>}
    >
      <p className="break-all text-sm">确定将「{page.title || "无标题"}」及其子页面移至回收站吗？</p>
      <p className="mt-2 text-xs text-[var(--cn-text-secondary)]">可在 30 天内从回收站恢复。</p>
    </Modal>
  );
}
