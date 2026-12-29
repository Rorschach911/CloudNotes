import { Button, EmptyState, Input, Modal, useToast } from "@cloudnotes/ui";
import { RotateCcw, Search, Trash2 } from "lucide-react";
import React, { useEffect, useMemo, useState } from "react";
import { formatDateTime } from "@/lib/format";
import { formatAppError } from "@/lib/ipc";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export function TrashModal() {
  const { pushToast } = useToast();
  const open = useUiStore((s) => s.trashOpen);
  const setOpen = useUiStore((s) => s.setTrashOpen);

  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const trash = useWorkspaceStore((s) => s.trash);
  const loadTrash = useWorkspaceStore((s) => s.loadTrash);
  const restorePage = useWorkspaceStore((s) => s.restorePage);
  const purgeTrash = useWorkspaceStore((s) => s.purgeTrash);

  const [query, setQuery] = useState("");
  const [busyId, setBusyId] = useState<string | null>(null);
  const [purgingAll, setPurgingAll] = useState(false);

  useEffect(() => {
    if (open && activeWorkspaceId) {
      void loadTrash(activeWorkspaceId);
    }
  }, [open, activeWorkspaceId, loadTrash]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return trash;
    return trash.filter((n) => n.title.toLowerCase().includes(q));
  }, [trash, query]);

  const handleRestore = async (pageId: string) => {
    if (!activeWorkspaceId) return;
    setBusyId(pageId);
    try {
      await restorePage(activeWorkspaceId, pageId);
      pushToast({ title: "已从回收站恢复页面", variant: "success" });
    } catch (err) {
      pushToast({ title: "恢复失败", description: formatAppError(err), variant: "error" });
    } finally {
      setBusyId(null);
    }
  };

  const handlePurgeOne = async (pageId: string, title: string) => {
    if (!activeWorkspaceId) return;
    if (!window.confirm(`将永久删除「${title}」、其子页面和所有历史版本，确定继续吗？`)) return;
    setBusyId(pageId);
    try {
      await purgeTrash(activeWorkspaceId, [pageId]);
      pushToast({ title: "已彻底删除", variant: "info" });
    } catch (err) {
      pushToast({ title: "删除失败", description: formatAppError(err), variant: "error" });
    } finally {
      setBusyId(null);
    }
  };

  const handlePurgeAll = async () => {
    if (!activeWorkspaceId || trash.length === 0) return;
    if (!window.confirm(`确定彻底清空回收站中的全部 ${trash.length} 项及其历史版本吗？此操作不可撤销。`)) {
      return;
    }
    setPurgingAll(true);
    try {
      await purgeTrash(activeWorkspaceId, null);
      pushToast({ title: `已清空回收站（共 ${trash.length} 项）`, variant: "info" });
    } catch (err) {
      pushToast({ title: "清空失败", description: formatAppError(err), variant: "error" });
    } finally {
      setPurgingAll(false);
    }
  };

  return (
    <Modal
      open={open}
      onClose={() => setOpen(false)}
      size="md"
      title={
        <span className="flex items-center gap-2">
          <Trash2 size={16} /> 回收站 ({trash.length})
        </span>
      }
      footer={
        <div className="flex w-full items-center justify-between">
          <Button
            variant="danger"
            size="sm"
            loading={purgingAll}
            disabled={trash.length === 0}
            onClick={() => void handlePurgeAll()}
          >
            清空回收站
          </Button>
          <Button variant="secondary" size="sm" onClick={() => setOpen(false)}>
            关闭
          </Button>
        </div>
      }
    >
      <div className="space-y-3">
        <p className="m-0 text-xs leading-relaxed text-[var(--cn-text-secondary)]">
          回收站保留 30 天。到期或手动彻底删除后，文档及其历史版本将一并删除。
        </p>
        <Input
          inputSize="sm"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="搜索已删除的文档或文件夹..."
          leftIcon={<Search size={14} />}
        />

        {filtered.length === 0 ? (
          <EmptyState
            icon={<Trash2 size={20} />}
            title={trash.length ? "未找到匹配的页面" : "回收站为空"}
            description={trash.length ? "请尝试其他关键词。" : "删除的页面和文件夹会显示在这里。"}
          />
        ) : (
          <div className="divide-y divide-[var(--cn-border)] rounded-xl border border-[var(--cn-border)]">
            {filtered.map((item) => (
              <div
                key={item.id}
                className="flex flex-col justify-between gap-2 px-3 py-2.5 sm:flex-row sm:items-center"
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-1.5 text-sm font-medium text-[var(--cn-text-primary)]">
                    <span>
                      {item.icon ||
                        (item.node_type === "folder"
                          ? "📁"
                          : item.node_type === "database"
                            ? "🗂️"
                            : "📄")}
                    </span>
                    <span className="truncate">{item.title || "无标题"}</span>
                  </div>
                  <div className="text-[11px] text-[var(--cn-text-muted)]">
                    {item.deleted_at == null ? "删除时间未知" : (
                      <>
                        <div>删除于 {formatDateTime(item.deleted_at)}</div>
                        <div>到期于 {formatDateTime(item.deleted_at + 30 * 86_400_000)}</div>
                      </>
                    )}
                  </div>
                </div>
                <div className="flex shrink-0 items-center justify-end gap-1">
                  <Button
                    variant="secondary"
                    size="sm"
                    loading={busyId === item.id}
                    leftIcon={<RotateCcw size={13} />}
                    onClick={() => void handleRestore(item.id)}
                  >
                    恢复
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={busyId === item.id}
                    onClick={() => void handlePurgeOne(item.id, item.title)}
                  >
                    彻底删除
                  </Button>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </Modal>
  );
}
