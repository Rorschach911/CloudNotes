import type { AttachmentMeta, FolderItemsResponse, PageNode } from "@cloudnotes/shared-types";
import { Badge, Button, EmptyState, IconButton, useToast } from "@cloudnotes/ui";
import {
  File,
  FilePlus2,
  FileText,
  Film,
  Folder,
  FolderPlus,
  Image as ImageIcon,
  LayoutGrid,
  List,
  Loader2,
  Music,
  Upload,
} from "lucide-react";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  detectMediaCategory,
  formatBytes,
  formatDateTime,
  type MediaCategory,
} from "@/lib/format";
import {
  formatAppError,
  getFolderItems,
  ingestAttachmentBytes,
  resolveBlobUrl,
} from "@/lib/ipc";
import { SecureMediaPreviewModal } from "@/features/media/SecureMediaPreviewModal";
import { useTabsStore } from "@/stores/tabsStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export interface FolderViewProps {
  workspaceId: string;
  folderId: string;
  pane: "left" | "right";
}

type FilterType = "all" | MediaCategory;

const FILTER_OPTIONS: { id: FilterType; label: string }[] = [
  { id: "all", label: "全部" },
  { id: "pdf", label: "PDF" },
  { id: "image", label: "图片" },
  { id: "audio", label: "音频" },
  { id: "video", label: "视频" },
  { id: "other", label: "其他" },
];

export function FolderView({ workspaceId, folderId, pane }: FolderViewProps) {
  const { pushToast } = useToast();
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const pageTree = useWorkspaceStore((s) => s.pageTree);
  const createPage = useWorkspaceStore((s) => s.createPage);
  const updatePageMeta = useWorkspaceStore((s) => s.updatePageMeta);
  const openPage = useTabsStore((s) => s.openPage);
  const syncTabMeta = useTabsStore((s) => s.syncTabMeta);

  const folderNode = useMemo(
    () => pageTree.find((n) => n.id === folderId) ?? null,
    [pageTree, folderId],
  );

  const [data, setData] = useState<FolderItemsResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [viewMode, setViewMode] = useState<"grid" | "list">("grid");
  const [filter, setFilter] = useState<FilterType>("all");
  const [titleDraft, setTitleDraft] = useState(folderNode?.title ?? "文件夹");
  const [dragActive, setDragActive] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [previewAttachment, setPreviewAttachment] = useState<AttachmentMeta | null>(null);

  useEffect(() => {
    if (folderNode) {
      setTitleDraft(folderNode.title);
    }
  }, [folderNode]);

  const loadFolder = useCallback(async () => {
    setLoading(true);
    try {
      const res = await getFolderItems(workspaceId, folderId);
      setData(res);
    } catch (err) {
      pushToast({
        title: "读取文件夹内容失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setLoading(false);
    }
  }, [workspaceId, folderId, pushToast]);

  useEffect(() => {
    void loadFolder();
  }, [loadFolder]);

  const commitTitle = async () => {
    const trimmed = titleDraft.trim() || "未命名文件夹";
    if (!folderNode || trimmed === folderNode.title) return;
    try {
      await updatePageMeta({
        workspace_id: workspaceId,
        page_id: folderId,
        title: trimmed,
      });
      syncTabMeta(folderId, { title: trimmed });
    } catch (err) {
      pushToast({ title: "重命名失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleCreateChild = async (nodeType: "document" | "folder") => {
    try {
      const created = await createPage({
        workspace_id: workspaceId,
        parent_id: folderId,
        node_type: nodeType,
        title: nodeType === "folder" ? "新建子文件夹" : "无标题文档",
        icon: nodeType === "folder" ? "📁" : null,
      });
      await loadFolder();
      openPage({
        workspaceId,
        pageId: created.id,
        title: created.title,
        icon: created.icon,
        pane,
      });
    } catch (err) {
      pushToast({ title: "创建失败", description: formatAppError(err), variant: "error" });
    }
  };

  const ingestFiles = async (files: FileList | File[]) => {
    const list = Array.from(files);
    if (list.length === 0) return;
    setUploading(true);
    let successCount = 0;
    try {
      for (const file of list) {
        const buf = await file.arrayBuffer();
        const bytes = Array.from(new Uint8Array(buf));
        await ingestAttachmentBytes({
          workspace_id: workspaceId,
          page_id: folderId,
          block_id: null,
          original_name: file.name,
          mime_type: file.type || null,
          bytes,
        });
        successCount++;
      }
      if (successCount > 0) {
        pushToast({
          title: `已加密导入 ${successCount} 个文件`,
          description: "所有文件均已按 AES-256-GCM 分块流式加密入库。",
          variant: "success",
        });
        await loadFolder();
      }
    } catch (err) {
      pushToast({
        title: "加密文件导入失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setUploading(false);
    }
  };

  const filteredAttachments = useMemo(() => {
    const list = data?.attachments ?? [];
    if (filter === "all") return list;
    return list.filter(
      (att) => detectMediaCategory(att.mime_type, att.original_name) === filter,
    );
  }, [data?.attachments, filter]);

  const subpages: PageNode[] = data?.subpages ?? [];

  const renderCategoryIcon = (cat: MediaCategory) => {
    switch (cat) {
      case "pdf":
        return <FileText size={22} className="text-[var(--cn-danger)]" />;
      case "image":
        return <ImageIcon size={22} className="text-[var(--cn-accent)]" />;
      case "audio":
        return <Music size={22} className="text-[var(--cn-success)]" />;
      case "video":
        return <Film size={22} className="text-[var(--cn-warning)]" />;
      default:
        return <File size={22} className="text-[var(--cn-text-secondary)]" />;
    }
  };

  return (
    <div
      className={`relative flex h-full flex-col overflow-hidden bg-[var(--cn-bg-app)] ${
        dragActive ? "ring-2 ring-inset ring-[var(--cn-accent)]" : ""
      }`}
      onDragOver={(e) => {
        e.preventDefault();
        if (!dragActive) setDragActive(true);
      }}
      onDragLeave={(e) => {
        if (e.currentTarget === e.target) setDragActive(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDragActive(false);
        if (e.dataTransfer.files?.length) {
          void ingestFiles(e.dataTransfer.files);
        }
      }}
    >
      <input
        ref={fileInputRef}
        type="file"
        multiple
        className="hidden"
        onChange={(e) => {
          if (e.target.files?.length) {
            void ingestFiles(e.target.files);
          }
          e.target.value = "";
        }}
      />

      {dragActive && (
        <div className="pointer-events-none absolute inset-0 z-20 flex flex-col items-center justify-center bg-[var(--cn-accent-soft)] backdrop-blur-xs">
          <Upload size={36} className="mb-2 text-[var(--cn-accent)]" />
          <div className="text-sm font-semibold text-[var(--cn-accent)]">
            释放鼠标以加密导入文件至当前文件夹
          </div>
        </div>
      )}

      {/* Header & Controls */}
      <div className="shrink-0 border-b border-[var(--cn-border)] px-5 py-4 sm:px-8">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 flex-1 items-center gap-2.5">
            <span className="text-2xl">{folderNode?.icon || "📁"}</span>
            <input
              type="text"
              value={titleDraft}
              onChange={(e) => setTitleDraft(e.target.value)}
              onBlur={() => void commitTitle()}
              onKeyDown={(e) => {
                if (e.key === "Enter") void commitTitle();
              }}
              className="min-w-0 flex-1 border-0 bg-transparent text-xl font-bold text-[var(--cn-text-primary)] outline-none"
            />
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <Button
              variant="secondary"
              size="sm"
              leftIcon={<FilePlus2 size={14} />}
              onClick={() => void handleCreateChild("document")}
            >
              新建文档
            </Button>
            <Button
              variant="secondary"
              size="sm"
              leftIcon={<FolderPlus size={14} />}
              onClick={() => void handleCreateChild("folder")}
            >
              子文件夹
            </Button>
            <Button
              variant="primary"
              size="sm"
              loading={uploading}
              leftIcon={<Upload size={14} />}
              onClick={() => fileInputRef.current?.click()}
            >
              上传加密文件
            </Button>
          </div>
        </div>

        {/* Filter Pills + Grid/List Toggle */}
        <div className="mt-3.5 flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-1.5">
            {FILTER_OPTIONS.map((opt) => (
              <button
                key={opt.id}
                type="button"
                onClick={() => setFilter(opt.id)}
                className={`rounded-full px-3 py-1 text-xs font-medium transition-colors ${
                  filter === opt.id
                    ? "bg-[var(--cn-accent)] text-[var(--cn-accent-fg)]"
                    : "bg-[var(--cn-bg-elevated)] text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)]"
                }`}
              >
                {opt.label}
              </button>
            ))}
          </div>

          <div className="flex items-center gap-1 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-0.5">
            <IconButton
              label="网格视图"
              size="xs"
              active={viewMode === "grid"}
              onClick={() => setViewMode("grid")}
            >
              <LayoutGrid size={14} />
            </IconButton>
            <IconButton
              label="列表视图"
              size="xs"
              active={viewMode === "list"}
              onClick={() => setViewMode("list")}
            >
              <List size={14} />
            </IconButton>
          </div>
        </div>
      </div>

      {/* Body */}
      <div className="flex-1 overflow-y-auto px-5 py-5 sm:px-8">
        {loading ? (
          <div className="flex h-48 items-center justify-center gap-2 text-sm text-[var(--cn-text-secondary)]">
            <Loader2 size={18} className="animate-spin text-[var(--cn-accent)]" />
            <span>加载加密文件夹内容...</span>
          </div>
        ) : (
          <div className="space-y-6">
            {/* Subpages Section */}
            {subpages.length > 0 && (
              <section>
                <div className="mb-2.5 flex items-center justify-between">
                  <h3 className="m-0 text-xs font-semibold uppercase tracking-wide text-[var(--cn-text-muted)]">
                    子页面与文件夹 ({subpages.length})
                  </h3>
                </div>
                {viewMode === "grid" ? (
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
                    {subpages.map((node) => (
                      <button
                        key={node.id}
                        type="button"
                        onClick={() =>
                          openPage({
                            workspaceId,
                            pageId: node.id,
                            title: node.title,
                            icon: node.icon,
                            pane,
                          })
                        }
                        className="flex flex-col items-start gap-2 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-3.5 text-left transition-all hover:border-[var(--cn-accent)] hover:shadow-sm"
                      >
                        <div className="flex w-full items-center justify-between">
                          <span className="text-xl">
                            {node.icon ||
                              (node.node_type === "folder"
                                ? "📁"
                                : node.node_type === "database"
                                  ? "🗂️"
                                  : "📄")}
                          </span>
                          <Badge variant="default" size="sm">
                            {node.node_type === "folder"
                              ? "文件夹"
                              : node.node_type === "database"
                                ? "多维表"
                                : "文档"}
                          </Badge>
                        </div>
                        <div className="w-full truncate text-sm font-medium text-[var(--cn-text-primary)]">
                          {node.title || "无标题"}
                        </div>
                        <div className="text-[11px] text-[var(--cn-text-muted)]">
                          更新于 {formatDateTime(node.updated_at)}
                        </div>
                      </button>
                    ))}
                  </div>
                ) : (
                  <div className="divide-y divide-[var(--cn-border)] rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)]">
                    {subpages.map((node) => (
                      <button
                        key={node.id}
                        type="button"
                        onClick={() =>
                          openPage({
                            workspaceId,
                            pageId: node.id,
                            title: node.title,
                            icon: node.icon,
                            pane,
                          })
                        }
                        className="flex w-full items-center justify-between gap-3 px-3.5 py-2.5 text-left hover:bg-[var(--cn-bg-hover)]"
                      >
                        <div className="flex min-w-0 items-center gap-2.5">
                          <span>
                            {node.icon ||
                              (node.node_type === "folder"
                                ? "📁"
                                : node.node_type === "database"
                                  ? "🗂️"
                                  : "📄")}
                          </span>
                          <span className="truncate text-sm font-medium text-[var(--cn-text-primary)]">
                            {node.title || "无标题"}
                          </span>
                        </div>
                        <span className="shrink-0 text-xs text-[var(--cn-text-muted)]">
                          {formatDateTime(node.updated_at)}
                        </span>
                      </button>
                    ))}
                  </div>
                )}
              </section>
            )}

            {/* Encrypted Attachments Section */}
            <section>
              <div className="mb-2.5 flex items-center justify-between">
                <h3 className="m-0 text-xs font-semibold uppercase tracking-wide text-[var(--cn-text-muted)]">
                  加密云盘文件 ({filteredAttachments.length})
                </h3>
                <span className="text-[11px] text-[var(--cn-text-muted)]">
                  支持直接拖拽任意本地文件至此区域自动加密入库
                </span>
              </div>

              {filteredAttachments.length === 0 ? (
                <EmptyState
                  icon={<Folder size={22} />}
                  title="当前筛选下暂无加密附件"
                  description="拖拽 PDF、图片、音视频或其他文件到窗口中，即可零明文加密归档并随时内置预览。"
                  action={
                    <Button
                      variant="secondary"
                      size="sm"
                      leftIcon={<Upload size={14} />}
                      onClick={() => fileInputRef.current?.click()}
                    >
                      选择文件加密上传
                    </Button>
                  }
                />
              ) : viewMode === "grid" ? (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
                  {filteredAttachments.map((att) => {
                    const cat = detectMediaCategory(att.mime_type, att.original_name);
                    const thumbSrc =
                      cat === "image"
                        ? resolveBlobUrl(att.thumb_uri ?? att.blob_uri)
                        : null;
                    return (
                      <button
                        key={att.id}
                        type="button"
                        onClick={() => setPreviewAttachment(att)}
                        className="group flex flex-col overflow-hidden rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] text-left transition-all hover:border-[var(--cn-accent)] hover:shadow-sm"
                      >
                        <div className="flex h-32 w-full items-center justify-center overflow-hidden bg-[var(--cn-bg-elevated)]">
                          {thumbSrc ? (
                            <img
                              src={thumbSrc}
                              alt={att.original_name}
                              className="h-full w-full object-cover transition-transform duration-200 group-hover:scale-105"
                            />
                          ) : (
                            <div className="flex flex-col items-center gap-1.5">
                              {renderCategoryIcon(cat)}
                              <span className="text-[10px] uppercase tracking-wider text-[var(--cn-text-muted)]">
                                {cat}
                              </span>
                            </div>
                          )}
                        </div>
                        <div className="w-full p-3">
                          <div className="truncate text-xs font-semibold text-[var(--cn-text-primary)]">
                            {att.original_name}
                          </div>
                          <div className="mt-1 flex items-center justify-between text-[11px] text-[var(--cn-text-muted)]">
                            <span>{formatBytes(att.size_bytes)}</span>
                            <span>{formatDateTime(att.created_at).slice(0, 10)}</span>
                          </div>
                        </div>
                      </button>
                    );
                  })}
                </div>
              ) : (
                <div className="divide-y divide-[var(--cn-border)] rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)]">
                  {filteredAttachments.map((att) => {
                    const cat = detectMediaCategory(att.mime_type, att.original_name);
                    return (
                      <button
                        key={att.id}
                        type="button"
                        onClick={() => setPreviewAttachment(att)}
                        className="flex w-full items-center justify-between gap-3 px-3.5 py-2.5 text-left hover:bg-[var(--cn-bg-hover)]"
                      >
                        <div className="flex min-w-0 items-center gap-2.5">
                          {renderCategoryIcon(cat)}
                          <div className="min-w-0">
                            <div className="truncate text-sm font-medium text-[var(--cn-text-primary)]">
                              {att.original_name}
                            </div>
                            <div className="text-[11px] text-[var(--cn-text-muted)]">
                              {att.mime_type}
                            </div>
                          </div>
                        </div>
                        <div className="flex shrink-0 items-center gap-4 text-xs text-[var(--cn-text-muted)]">
                          <span>{formatBytes(att.size_bytes)}</span>
                          <span>{formatDateTime(att.created_at)}</span>
                        </div>
                      </button>
                    );
                  })}
                </div>
              )}
            </section>
          </div>
        )}
      </div>

      {/* Zero-plaintext Media Preview Modal */}
      <SecureMediaPreviewModal
        open={Boolean(previewAttachment)}
        onClose={() => setPreviewAttachment(null)}
        workspaceId={workspaceId}
        attachment={previewAttachment}
      />
    </div>
  );
}
