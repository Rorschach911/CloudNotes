import {
  BlockEditor,
  SLASH_MENU_ITEMS,
  type BlockCandidate,
  type BlockEditorHandle,
  type EditorSaveState,
} from "@cloudnotes/editor";
import type {
  BlockMutation,
  BlockPreview,
  BlockRecord,
  EditorUploadResult,
  PageExportFormat,
  PageMeta,
  PageProps,
  TocHeadingItem,
} from "@cloudnotes/shared-types";
import { Badge, Button, EmojiPicker, IconButton, Popover, useToast } from "@cloudnotes/ui";
import { printWebPage } from "@/lib/web";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  Camera,
  Columns2,
  Download,
  FileCode2,
  FileText,
  Hash,
  Image as ImageIcon,
  FileVideo,
  Paperclip,
  Loader2,
  Lock,
  Maximize2,
  Minimize2,
  Plus,
  Smile,
  Star,
  Trash2,
  Type,
  Unlock,
} from "lucide-react";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  COVER_GRADIENT_PRESETS,
  EMOJI_PRESETS,
  WORKSPACE_ACCENT_PRESETS,
} from "@/lib/format";
import {
  emitPageBlocksSynced,
  registerEditor,
  subscribePageBlocksSynced,
} from "@/lib/editorRegistry";
import {
  createDatabase,
  createPageSnapshot,
  exportPageDocument,
  isTauriRuntime,
  formatAppError,
  getBlockPreview,
  parseAppError,
  uploadAttachment,
  resolveBlobUrl,
  searchWorkspace,
} from "@/lib/ipc";
import { DatabaseView } from "@/features/database/DatabaseView";
import { RowPropertiesHeader } from "@/features/database/RowPropertiesHeader";
import { PdfCanvasReader, SecureMediaPreviewModal } from "@/features/media/SecureMediaPreviewModal";
import { MoveToTrashDialog } from "@/features/modals/MoveToTrashDialog";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { BlockConflictDialog } from "./BlockConflictDialog";
import { useWorkbench } from "@/features/workspace/WorkbenchProvider";
import { PageTimes } from "@/features/workspace/PageTimes";
import { DocumentSession, readDraft, type Conflict, type SavedDraft } from "./documentSession";

export interface DocumentViewProps {
  workspaceId: string;
  pageId: string;
  pane: "left" | "right";
  isMobile?: boolean;
}

function renderWebPdf(src: string) {
  return /^(?:\/api\/blob\/|cn-remote:\/\/localhost\/|https?:\/\/cn-remote\.localhost\/)/.test(src) ? <PdfCanvasReader blobUrl={src} /> : null;
}

const DEFAULT_PAGE_PROPS: PageProps = {
  full_width: false,
  font_family: "sans",
  small_text: false,
  read_only_lock: false,
  show_toc: true,
};

function parseCoverCss(coverJson: string | null): string | null {
  if (!coverJson) return null;
  try {
    const parsed = JSON.parse(coverJson) as { css?: string; gradient?: string };
    return parsed.css ?? parsed.gradient ?? null;
  } catch {
    return coverJson.startsWith("linear-gradient") ? coverJson : null;
  }
}

function computeWordStats(blocks: BlockRecord[]) {
  const joined = blocks.map((b) => b.plain_text || "").join("\n");
  const chars = joined.replace(/\s+/g, "").length;
  const cjk = (joined.match(/[\u4e00-\u9fff]/g) || []).length;
  const latinWords = (joined.replace(/[\u4e00-\u9fff]/g, " ").match(/[A-Za-z0-9_]+/g) || []).length;
  return {
    words: cjk + latinWords,
    chars,
    blocks: blocks.length,
  };
}

export function DocumentView(props: DocumentViewProps) {
  return <DocumentPane key={`${props.pane}:${props.workspaceId}:${props.pageId}`} {...props} />;
}

function DocumentPane({
  workspaceId,
  pageId,
  pane,
  isMobile = false,
}: DocumentViewProps) {
  const { pushToast } = useToast();
  const { data: workbench } = useWorkbench();
  const editorRef = useRef<BlockEditorHandle | null>(null);
  const titleInputRef = useRef<HTMLInputElement | null>(null);

  const pageTree = useWorkspaceStore((s) => s.pageTree);
  const tags = useWorkspaceStore((s) => s.tags);
  const pageTagsMap = useWorkspaceStore((s) => s.pageTagsMap);
  const createPage = useWorkspaceStore((s) => s.createPage);
  const updatePageMeta = useWorkspaceStore((s) => s.updatePageMeta);
  const upsertTag = useWorkspaceStore((s) => s.upsertTag);
  const changePageTag = useWorkspaceStore((s) => s.changePageTag);

  const activePane = useTabsStore((s) => s.activePane);
  const openPage = useTabsStore((s) => s.openPage);
  const openInSplit = useTabsStore((s) => s.openInSplit);
  const syncTabMeta = useTabsStore((s) => s.syncTabMeta);
  const pendingFocusBlockId = useTabsStore((s) => s.pendingFocusBlockId);
  const setPendingFocusBlockId = useTabsStore((s) => s.setPendingFocusBlockId);

  const setActiveTocHeadings = useUiStore((s) => s.setActiveTocHeadings);
  const setActiveWordStats = useUiStore((s) => s.setActiveWordStats);

  const [pageMeta, setPageMeta] = useState<PageMeta | null>(null);
  const [blocks, setBlocks] = useState<BlockRecord[]>([]);
  const [titleDraft, setTitleDraft] = useState("");
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [savingSnapshot, setSavingSnapshot] = useState(false);
  const [confirmTrash, setConfirmTrash] = useState(false);
  const printRef = useRef<HTMLDivElement>(null);
  const [mobileToolbarContainer, setMobileToolbarContainer] = useState<HTMLDivElement | null>(null);
  const [exportingFormat, setExportingFormat] = useState<PageExportFormat | null>(null);

  // New tag creation inside popover
  const [newTagName, setNewTagName] = useState("");

  // Image lightbox state
  const [attachment, setAttachment] = useState<EditorUploadResult | null>(null);
  const [lightbox, setLightbox] = useState<{ src: string; caption?: string } | null>(null);

  const [saveState, setSaveState] = useState<EditorSaveState>({ status: "saved" });
  const [draftError, setDraftError] = useState<string | null>(null);
  const [cacheError, setCacheError] = useState<string | null>(null);
  const [session] = useState(() => new DocumentSession(workspaceId, pageId, pane,
    err => setDraftError(err ? formatAppError(err) : null),
    err => setCacheError(err ? formatAppError(err) : null)));
  const [draft, setDraft] = useState<SavedDraft | null>(null);
  const [conflict, setConflict] = useState<Conflict | null>(null);
  const [editorVersion, setEditorVersion] = useState(0);
  const mounted = useRef(false);
  const dirty = useRef(false);
  const deferredReload = useRef<string | null>(null);
  const titleDirty = useRef(false);
  const isActivePane = activePane === pane;

  const loadDocument = useCallback(
    async (silent = false) => {
      if (!silent) {
        setLoading(true);
        setLoadError(null);
      }
      try {
        const res = await session.load(!silent);
        if (!res || !mounted.current) return;
        if (!silent) {
          setDraft(res.draft);
          dirty.current = Boolean(res.draft);
          setLoading(false);
        }
        deferredReload.current = null;
        setPageMeta(res.page);
        useWorkspaceStore.getState().recordPageTime(workspaceId, pageId, res.page.updated_at);
        if (!titleDirty.current) setTitleDraft(res.page.title);
        setBlocks(res.blocks);
        setEditorVersion(v => v + 1);
        syncTabMeta(pageId, { title: res.page.title, icon: res.page.icon });
      } catch (err) {
        if (!silent) {
          setLoadError(formatAppError(err));
          setLoading(false);
        }
      }
    },
    [session, workspaceId, pageId, syncTabMeta],
  );

  useEffect(() => {
    mounted.current = true;
    void loadDocument(false);
    return () => {
      mounted.current = false;
      session.invalidate();
    };
  }, [loadDocument, session]);

  useEffect(() => {
    if (isActivePane && !loading) {
      setActiveWordStats(computeWordStats(blocks));
      setActiveTocHeadings(editorRef.current?.getTocHeadings() ?? []);
    }
  }, [isActivePane, loading, blocks, setActiveWordStats, setActiveTocHeadings]);

  // Register BlockEditorHandle in global editor registry for flushNow() on tab switch / blur / lock
  useEffect(() => {
    if (!editorRef.current) return;
    return registerEditor({
      key: `${pane}:${workspaceId}:${pageId}`,
      pane,
      workspaceId,
      pageId,
      handle: editorRef.current,
    });
  }, [pane, workspaceId, pageId, loading, editorVersion]);

  // Live reload when `page:blocks_synced` arrives for this page from another pane or cloud sync
  useEffect(() => {
    return subscribePageBlocksSynced((ev) => {
      if (ev.workspace_id !== workspaceId || ev.page_id !== pageId) return;
      if (ev.hlc && ev.hlc === session.hlc) return;
      deferredReload.current = ev.hlc ?? "";
      if (!dirty.current && !loading) void loadDocument(true);
    });
  }, [workspaceId, pageId, loadDocument, session, loading]);

  // Consume pendingFocusBlockId (from backlinks, TOC, or command palette)
  useEffect(() => {
    if (!pendingFocusBlockId || loading || !isActivePane) return;
    const target = pendingFocusBlockId;
    const timer = window.setTimeout(() => {
      editorRef.current?.focusBlock(target);
      setPendingFocusBlockId(null);
    }, 120);
    return () => window.clearTimeout(timer);
  }, [pendingFocusBlockId, loading, isActivePane, setPendingFocusBlockId]);

  const handleMutations = useCallback(
    async (mutations: BlockMutation[]) => {
      const res = await session.save(mutations);
      if (res.updated_at !== undefined) {
        useWorkspaceStore.getState().recordPageTime(workspaceId, pageId, res.updated_at);
      }
      if (!isTauriRuntime()) {
        emitPageBlocksSynced({
          workspace_id: workspaceId, page_id: pageId, hlc: res.latest_hlc,
          updated_block_ids: res.updated_block_ids, source: "web",
        });
      }
    },
    [workspaceId, pageId, session],
  );

  const clearDraft = () => session.clearDraft().then(
    () => setDraftError(null),
    err => setDraftError(formatAppError(err)),
  );

  const handleSaveState = (state: EditorSaveState) => {
    dirty.current = state.status !== "saved";
    if (state.status === "saved") void clearDraft();
    if (!mounted.current) return;
    setSaveState(state);
    if (state.status === "error" && parseAppError(state.error)?.code === "BlockConflict") {
      setConflict({ mutations: state.mutations, expectedHlcs: session.expected(state.mutations) });
    }
    if (state.status === "saved" && deferredReload.current !== null) {
      if (deferredReload.current !== session.hlc) void loadDocument(true);
      else deferredReload.current = null;
    }
  };

  const dismissDraft = async () => {
    try {
      await session.clearDraft();
      setDraft(null);
      dirty.current = false;
      if (deferredReload.current !== null) void loadDocument(true);
    } catch (err) {
      pushToast({ title: "清除草稿失败", description: formatAppError(err), variant: "error" });
    }
  };

  const recoverDraft = () => {
    const editor = editorRef.current?.getEditor();
    if (!draft || !editor) return;
    try {
      const { doc, conflict, changed } = readDraft(draft, session.hlc, blocks);
      const node = editor.schema.nodeFromJSON(doc);
      node.check();
      if (conflict) {
        setConflict(conflict);
      } else if (changed || node.eq(editor.state.doc)) {
        void dismissDraft();
      } else {
        if (!editor.commands.setContent(node.toJSON(), true)) throw new Error("编辑器拒绝了草稿内容");
        setDraft(null);
      }
    } catch (err) {
      pushToast({ title: "恢复草稿失败", description: formatAppError(err), variant: "error" });
    }
  };

  const finishMerge = async () => {
    editorRef.current?.discardPending();
    setConflict(null);
    setSaveState({ status: "saved" });
    dirty.current = false;
    setLoading(true);
    await clearDraft();
    if (mounted.current) await loadDocument(false);
  };

  const commitTitle = async (overrideTitle?: string) => {
    if (!pageMeta) return;
    const trimmed = (overrideTitle ?? titleDraft).trim() || "无标题文档";
    if (trimmed === pageMeta.title) {
      titleDirty.current = false;
      return;
    }
    try {
      const updated = await updatePageMeta({
        workspace_id: workspaceId,
        page_id: pageId,
        title: trimmed,
      });
      setPageMeta(updated);
      if (titleInputRef.current?.value.trim() === trimmed || !titleInputRef.current?.value.trim()) {
        titleDirty.current = false;
        setTitleDraft(updated.title);
      }
      syncTabMeta(pageId, { title: updated.title });
    } catch (err) {
      pushToast({ title: "重命名失败", description: formatAppError(err), variant: "error" });
    }
  };

  const insertEmojiIntoTitle = (emoji: string) => {
    const input = titleInputRef.current;
    const start = input?.selectionStart ?? titleDraft.length;
    const end = input?.selectionEnd ?? titleDraft.length;
    const nextTitle = `${titleDraft.slice(0, start)}${emoji}${titleDraft.slice(end)}`;
    titleDirty.current = true;
    setTitleDraft(nextTitle);
    void commitTitle(nextTitle);
    window.setTimeout(() => {
      if (titleInputRef.current) {
        const pos = start + emoji.length;
        titleInputRef.current.focus();
        titleInputRef.current.setSelectionRange(pos, pos);
      }
    }, 0);
  };

  const handleCreateInlineDatabase = useCallback(
    async (title?: string) => {
      try {
        const created = await createDatabase({
          workspace_id: workspaceId,
          title: title?.trim() || "内联多维表",
          icon: "🗂️",
          is_inline: true,
        });
        return { databaseId: created.database.id, title: created.database.title };
      } catch (err) {
        pushToast({
          title: "创建内联多维表失败",
          description: formatAppError(err),
          variant: "error",
        });
        return null;
      }
    },
    [workspaceId, pushToast],
  );

  const renderEmbeddedDatabase = useCallback(
    (databaseId: string, viewId?: string | null) => (
      <DatabaseView
        workspaceId={workspaceId}
        databaseId={databaseId}
        initialViewId={viewId}
        pane={pane}
        inline
      />
    ),
    [workspaceId, pane],
  );

  const patchPageProps = async (partial: Partial<PageProps>) => {
    if (!pageMeta) return;
    const nextProps: PageProps = {
      ...(pageMeta.page_props ?? DEFAULT_PAGE_PROPS),
      ...partial,
    };
    setPageMeta({ ...pageMeta, page_props: nextProps });
    try {
      const updated = await updatePageMeta({
        workspace_id: workspaceId,
        page_id: pageId,
        page_props: nextProps,
      });
      setPageMeta(updated);
    } catch (err) {
      pushToast({ title: "更新页面属性失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleSetIcon = async (icon: string | null) => {
    if (!pageMeta) return;
    try {
      const updated = await updatePageMeta({
        workspace_id: workspaceId,
        page_id: pageId,
        icon,
      });
      setPageMeta(updated);
      syncTabMeta(pageId, { icon: updated.icon });
    } catch (err) {
      pushToast({ title: "更新图标失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleSetCover = async (css: string | null) => {
    if (!pageMeta) return;
    try {
      const updated = await updatePageMeta({
        workspace_id: workspaceId,
        page_id: pageId,
        cover_json: css ? JSON.stringify({ css }) : null,
      });
      setPageMeta(updated);
    } catch (err) {
      pushToast({ title: "更新封面失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleToggleFavorite = async () => {
    if (!pageMeta) return;
    try {
      const updated = await updatePageMeta({
        workspace_id: workspaceId,
        page_id: pageId,
        is_favorite: !pageMeta.is_favorite,
      });
      setPageMeta(updated);
    } catch (err) {
      pushToast({ title: "收藏操作失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleCreateSnapshot = async () => {
    setSavingSnapshot(true);
    try {
      await editorRef.current?.flushNow();
      await createPageSnapshot(workspaceId, pageId, "手动创建快照");
      pushToast({
        title: "已创建 Zstd 加密历史快照",
        description: "可在右侧检查器“信息与快照”中随时回溯恢复。",
        variant: "success",
      });
    } catch (err) {
      pushToast({ title: "创建快照失败", description: formatAppError(err), variant: "error" });
    } finally {
      setSavingSnapshot(false);
    }
  };

  const handleExportPage = async (format: PageExportFormat, close?: () => void) => {
    if (!pageMeta) return;
    close?.();
    const ext = format === "markdown" ? "md" : format === "docx" ? "docx" : "pdf";
    const filterName =
      format === "markdown"
        ? "Markdown 文档"
        : format === "docx"
          ? "Word 文档 (.docx)"
          : "PDF 文档 (.pdf)";
    const safeTitle = (titleDraft.trim() || pageMeta.title || "未命名文档")
      .replace(/[\\/:*?"<>|]/g, "_")
      .slice(0, 80);

    try {
      await editorRef.current?.flushNow();
      if (!isTauriRuntime() && format === "pdf") {
        printWebPage(printRef.current);
        return;
      }
      const targetPath = isTauriRuntime() ? await saveDialog({
        title: `导出为 ${filterName}`,
        defaultPath: `${safeTitle}.${ext}`,
        filters: [{ name: filterName, extensions: [ext] }],
      }) : "";
      if (targetPath === null) return;

      setExportingFormat(format);
      const res = await exportPageDocument({
        workspace_id: workspaceId,
        page_id: pageId,
        format,
        output_file_path: targetPath,
      });
      pushToast({
        title: `已导出为 ${ext.toUpperCase()}`,
        description: res.output_path,
        variant: "success",
      });
    } catch (err) {
      pushToast({
        title: `导出 ${ext.toUpperCase()} 失败`,
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setExportingFormat(null);
    }
  };

  const handleUploadFile = useCallback(
    async (file: File): Promise<EditorUploadResult | null> => {
      try {
        const meta = await uploadAttachment(file, workspaceId, pageId);
        return {
          attachmentId: meta.id,
          blobUri: meta.blob_uri,
          originalName: meta.original_name,
          mimeType: meta.mime_type,
          sizeBytes: meta.size_bytes,
        };
      } catch (err) {
        pushToast({
          title: "附件加密上传失败",
          description: formatAppError(err),
          variant: "error",
        });
        return null;
      }
    },
    [workspaceId, pageId, pushToast],
  );

  const handleCreateLinkedPage = useCallback(
    async (title: string): Promise<string | null> => {
      try {
        const created = await createPage({
          workspace_id: workspaceId,
          parent_id: pageMeta?.parent_id ?? null,
          node_type: "document",
          title: title.trim() || "无标题文档",
        });
        return created.id;
      } catch (err) {
        pushToast({ title: "创建双链页面失败", description: formatAppError(err), variant: "error" });
        return null;
      }
    },
    [workspaceId, pageMeta?.parent_id, createPage, pushToast],
  );

  const handleFetchBlockPreview = useCallback(
    async (_targetPageId: string, targetBlockId: string): Promise<BlockPreview | null> => {
      try {
        return await getBlockPreview(workspaceId, targetBlockId);
      } catch {
        return null;
      }
    },
    [workspaceId],
  );

  const handleSearchBlocks = useCallback(
    async (query: string): Promise<BlockCandidate[]> => {
      if (!query.trim()) return [];
      try {
        const hits = await searchWorkspace({
          query: query.trim(),
          workspace_ids: [workspaceId],
          scope: "content_only",
          limit: 12,
        });
        return hits
          .filter((h) => Boolean(h.block_id))
          .map((h) => ({
            blockId: h.block_id as string,
            pageId: h.page_id,
            pageTitle: h.title,
            text: h.snippet,
          }));
      } catch {
        return [];
      }
    },
    [workspaceId],
  );

  const handleNavigatePage = useCallback(
    (targetPageId: string, blockId?: string) => {
      const node = pageTree.find((n) => n.id === targetPageId);
      openPage({
        workspaceId,
        pageId: targetPageId,
        title: node?.title ?? "文档",
        icon: node?.icon ?? null,
        blockId: blockId ?? null,
        pane,
      });
    },
    [pageTree, openPage, workspaceId, pane],
  );

  const handleTocChange = useCallback(
    (headings: TocHeadingItem[]) => {
      if (isActivePane) {
        setActiveTocHeadings(headings);
      }
    },
    [isActivePane, setActiveTocHeadings],
  );

  const assignedTags = useMemo(() => pageTagsMap[pageId] ?? [], [pageTagsMap, pageId]);
  const assignedTagIds = useMemo(() => new Set(assignedTags.map((t) => t.id)), [assignedTags]);

  const togglePageTag = async (tagId: string) => {
    try {
      await changePageTag(workspaceId, pageId, tagId, !assignedTagIds.has(tagId));
    } catch (err) {
      pushToast({ title: "更新标签失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleCreateAndAttachTag = async () => {
    const name = newTagName.trim();
    if (!name) return;
    try {
      const color =
        WORKSPACE_ACCENT_PRESETS[tags.length % WORKSPACE_ACCENT_PRESETS.length];
      const created = await upsertTag(workspaceId, name, color);
      setNewTagName("");
      await changePageTag(workspaceId, pageId, created.id, true);
    } catch (err) {
      pushToast({ title: "新建标签失败", description: formatAppError(err), variant: "error" });
    }
  };

  const pageProps = pageMeta?.page_props ?? DEFAULT_PAGE_PROPS;
  const coverCss = parseCoverCss(pageMeta?.cover_json ?? null);

  if (loading) {
    return (
      <div className="flex h-full items-center justify-center gap-2 text-sm text-[var(--cn-text-secondary)]">
        <Loader2 size={18} className="animate-spin text-[var(--cn-accent)]" />
        <span>正在解密文档内容...</span>
      </div>
    );
  }

  if (loadError || !pageMeta) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
        <div className="text-sm font-medium text-[var(--cn-danger)]">
          {loadError || "未能加载文档内容"}
        </div>
        <Button variant="secondary" size="sm" onClick={() => void loadDocument(false)}>
          重试加载
        </Button>
      </div>
    );
  }

  const fontClass =
    pageProps.font_family === "serif"
      ? "[font-family:var(--cn-font-serif)]"
      : pageProps.font_family === "mono"
        ? "[font-family:var(--cn-font-mono)]"
        : "[font-family:var(--cn-font-sans)]";

  return (
    <div className="flex h-full flex-col overflow-hidden bg-[var(--cn-bg-app)]">
      {/* Compact Page Properties Bar */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-[var(--cn-border)] bg-[var(--cn-bg-app)] px-3 py-1.5">
        <div className="flex flex-wrap items-center gap-1">
          <IconButton
            label={pageMeta.is_favorite ? "取消收藏" : "收藏页面"}
            size="sm"
            active={pageMeta.is_favorite}
            onClick={() => void handleToggleFavorite()}
          >
            <Star size={14} fill={pageMeta.is_favorite ? "currentColor" : "none"} />
          </IconButton>

          <Popover
            trigger={
              <button
                type="button"
                className="flex h-7 items-center gap-1 rounded px-2 text-xs text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
              >
                <Hash size={13} />
                <span className="max-[375px]:sr-only">标签{assignedTags.length > 0 ? ` (${assignedTags.length})` : ""}</span>
              </button>
            }
            content={() => (
              <div className="w-56 space-y-2 p-1.5">
                <div className="text-[11px] font-semibold text-[var(--cn-text-muted)]">
                  页面标签
                </div>
                <div className="max-h-36 space-y-1 overflow-y-auto">
                  {tags.length === 0 ? (
                    <div className="py-2 text-center text-xs text-[var(--cn-text-muted)]">
                      暂无工作空间标签
                    </div>
                  ) : (
                    tags.map((tag) => {
                      const checked = assignedTagIds.has(tag.id);
                      return (
                        <button
                          key={tag.id}
                          type="button"
                          onClick={() => void togglePageTag(tag.id)}
                          className="flex w-full items-center justify-between rounded px-2 py-1 text-left text-xs hover:bg-[var(--cn-bg-hover)]"
                        >
                          <span className="flex items-center gap-1.5">
                            <span
                              className="h-2.5 w-2.5 rounded-full"
                              style={{ background: tag.color }}
                            />
                            <span className="text-[var(--cn-text-primary)]">{tag.name}</span>
                          </span>
                          {checked && (
                            <span className="text-[11px] font-semibold text-[var(--cn-accent)]">
                              ✓
                            </span>
                          )}
                        </button>
                      );
                    })
                  )}
                </div>
                <div className="flex items-center gap-1 border-t border-[var(--cn-border)] pt-2">
                  <input
                    type="text"
                    value={newTagName}
                    onChange={(e) => setNewTagName(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        void handleCreateAndAttachTag();
                      }
                    }}
                    placeholder="新建标签..."
                    className="h-7 flex-1 rounded border border-[var(--cn-border-strong)] bg-[var(--cn-bg-elevated)] px-2 text-xs text-[var(--cn-text-primary)] outline-none"
                  />
                  <IconButton
                    label="添加标签"
                    size="xs"
                    onClick={() => void handleCreateAndAttachTag()}
                  >
                    <Plus size={14} />
                  </IconButton>
                </div>
              </div>
            )}
          />

          <Popover
            trigger={
              <button
                type="button"
                className="flex h-7 items-center gap-1 rounded px-2 text-xs text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
              >
                <Type size={13} />
                <span className="max-[420px]:sr-only">
                  {pageProps.font_family === "serif"
                    ? "衬线"
                    : pageProps.font_family === "mono"
                      ? "等宽"
                      : "无衬线"}
                </span>
              </button>
            }
            content={(close) => (
              <div className="w-40 space-y-1 p-1">
                {(
                  [
                    { id: "sans", label: "无衬线 Sans" },
                    { id: "serif", label: "衬线体 Serif" },
                    { id: "mono", label: "等宽体 Mono" },
                  ] as const
                ).map((f) => (
                  <button
                    key={f.id}
                    type="button"
                    onClick={() => {
                      void patchPageProps({ font_family: f.id });
                      close();
                    }}
                    className={`flex w-full items-center justify-between rounded px-2.5 py-1.5 text-xs ${
                      pageProps.font_family === f.id
                        ? "bg-[var(--cn-accent-soft)] text-[var(--cn-accent)] font-medium"
                        : "text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                    }`}
                  >
                    <span>{f.label}</span>
                  </button>
                ))}
                <div className="my-1 border-t border-[var(--cn-border)]" />
                <button
                  type="button"
                  onClick={() => void patchPageProps({ small_text: !pageProps.small_text })}
                  className="flex w-full items-center justify-between rounded px-2.5 py-1.5 text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                >
                  <span>小字号模式</span>
                  <span>{pageProps.small_text ? "开" : "关"}</span>
                </button>
              </div>
            )}
          />

          {!isMobile && (
            <IconButton
              label={pageProps.full_width ? "切换标准页宽" : "切换宽屏模式"}
              size="sm"
              active={pageProps.full_width}
              onClick={() => void patchPageProps({ full_width: !pageProps.full_width })}
            >
              {pageProps.full_width ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
            </IconButton>
          )}

          <IconButton
            label={pageProps.read_only_lock ? "解除只读锁定" : "锁定页面为只读"}
            size="sm"
            active={pageProps.read_only_lock}
            onClick={() => void patchPageProps({ read_only_lock: !pageProps.read_only_lock })}
          >
            {pageProps.read_only_lock ? <Lock size={14} /> : <Unlock size={14} />}
          </IconButton>
        </div>

        <div className="flex items-center gap-1">
          <span role="status" className="px-1 text-xs text-[var(--cn-text-muted)]">
            {saveState.status === "pending" && "待保存"}
            {saveState.status === "saving" && "保存中…"}
            {saveState.status === "saved" && !draft && "已保存"}
            {(saveState.status === "retrying" || saveState.status === "error") && (
              <button
                type="button"
                className="text-[var(--cn-danger)] underline underline-offset-2"
                title={formatAppError(saveState.error)}
                onClick={() => void editorRef.current?.flushNow().catch(() => {})}
              >
                {parseAppError(saveState.error)?.code === "BlockConflict" ? "解决版本冲突" :
                  saveState.status === "retrying" ? "保存失败，正在重试" : "保存失败，点击重试"}
              </button>
            )}
          </span>
          {pageProps.read_only_lock && (
            <Badge variant="warning" size="sm">
              只读锁定
            </Badge>
          )}
          <Popover
            placement="bottom-end"
            trigger={
              <Button
                variant="ghost"
                size="sm"
                loading={exportingFormat !== null}
                leftIcon={<Download size={13} />}
              >
                {!isMobile && "导出"}
              </Button>
            }
            content={(close) => (
              <div className="w-48 space-y-1 p-1.5 text-xs">
                <div className="px-2 py-1 text-[11px] font-semibold text-[var(--cn-text-muted)]">
                  导出当前文档
                </div>
                <button
                  type="button"
                  onClick={() => void handleExportPage("markdown", close)}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                >
                  <FileCode2 size={14} className="text-[var(--cn-accent)]" />
                  <div>
                    <div className="font-medium">Markdown (.md)</div>
                    <div className="text-[10.5px] text-[var(--cn-text-muted)]">保留格式、表格与附件</div>
                  </div>
                </button>
                <button
                  type="button"
                  onClick={() => void handleExportPage("docx", close)}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                >
                  <FileText size={14} className="text-[#2563eb]" />
                  <div>
                    <div className="font-medium">Word (.docx)</div>
                    <div className="text-[10.5px] text-[var(--cn-text-muted)]">原生 Office 兼容格式</div>
                  </div>
                </button>
                <button
                  type="button"
                  onClick={() => void handleExportPage("pdf", close)}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                >
                  <Download size={14} className="text-[#dc2626]" />
                  <div>
                    <div className="font-medium">PDF (.pdf)</div>
                    <div className="text-[10.5px] text-[var(--cn-text-muted)]">{isTauriRuntime() ? "高清排版打印格式" : "使用浏览器打印或另存为 PDF"}</div>
                  </div>
                </button>
              </div>
            )}
          />
          <Button
            variant="ghost"
            size="sm"
            loading={savingSnapshot}
            leftIcon={<Camera size={13} />}
            onClick={() => void handleCreateSnapshot()}
          >
            {!isMobile && "创建快照"}
          </Button>
          {!isMobile && pane === "left" && (
            <IconButton
              label="在右侧分屏打开此页"
              size="sm"
              onClick={() => openInSplit(pageId)}
            >
              <Columns2 size={14} />
            </IconButton>
          )}
          <IconButton
            label="删除文章（移至回收站）"
            variant="danger"
            size={isMobile ? "md" : "sm"}
            onClick={() => setConfirmTrash(true)}
          >
            <Trash2 size={15} />
          </IconButton>
        </div>
      </div>

      {confirmTrash && (
        <MoveToTrashDialog workspaceId={workspaceId} page={pageMeta} onClose={() => setConfirmTrash(false)} />
      )}
      {cacheError && (
        <div role="status" className="px-4 py-1 text-xs text-[var(--cn-text-secondary)]">
          本机离线草稿不可用 · {cacheError}
        </div>
      )}
      {draftError && (
        <div role="alert" className="px-4 py-2 text-xs text-[var(--cn-danger)]">
          {saveState.status === "saved" ? "清除草稿失败" : "加密草稿未保存，请勿关闭页面"} · {draftError}
        </div>
      )}
      {draft && (
        <div role="alert" className="flex flex-wrap items-center gap-2 border-b border-[var(--cn-border)] bg-[var(--cn-accent-soft)] px-4 py-2 text-sm">
          <span className="flex-1">
            {draft.base_hlc === session.hlc
              ? "此页有尚未确认保存的加密草稿。"
              : "发现加密草稿。页面已更新，请先对比两个版本。"}
          </span>
          <Button variant="secondary" size="sm" onClick={() => {
            if (window.confirm("确认丢弃这份未保存的草稿？")) void dismissDraft();
          }}>丢弃草稿</Button>
          <Button variant="primary" size="sm" disabled={pageProps.read_only_lock} onClick={recoverDraft}>
            {draft.base_hlc === session.hlc ? "恢复草稿" : "对比并恢复"}
          </Button>
        </div>
      )}
      {conflict && (
        <BlockConflictDialog
          workspaceId={workspaceId}
          pageId={pageId}
          {...conflict}
          onClose={() => setConflict(null)}
          onResolved={() => void finishMerge()}
        />
      )}

      {/* Scrollable Document Canvas */}
      <div ref={printRef} className="flex-1 overflow-y-auto">
        {/* Optional Cover Banner */}
        {coverCss && (
          <div
            className="group relative h-32 w-full sm:h-40"
            style={{ background: coverCss }}
          >
            <div className="absolute right-3 bottom-2.5 flex items-center gap-1.5 opacity-0 transition-opacity group-hover:opacity-100">
              <Popover
                placement="bottom-end"
                trigger={
                  <Button variant="secondary" size="sm">
                    更换封面
                  </Button>
                }
                content={(close) => (
                  <div className="w-48 space-y-1.5 p-1.5">
                    {COVER_GRADIENT_PRESETS.map((preset) => (
                      <button
                        key={preset.id}
                        type="button"
                        onClick={() => {
                          void handleSetCover(preset.css);
                          close();
                        }}
                        className="flex w-full items-center gap-2 rounded px-2 py-1 text-xs hover:bg-[var(--cn-bg-hover)]"
                      >
                        <span
                          className="h-4 w-8 rounded"
                          style={{ background: preset.css }}
                        />
                        <span className="text-[var(--cn-text-primary)]">{preset.label}</span>
                      </button>
                    ))}
                    <button
                      type="button"
                      onClick={() => {
                        void handleSetCover(null);
                        close();
                      }}
                      className="w-full rounded px-2 py-1 text-left text-xs text-[var(--cn-danger)] hover:bg-[var(--cn-danger-soft)]"
                    >
                      移除封面
                    </button>
                  </div>
                )}
              />
            </div>
          </div>
        )}

        <div
          className={`mx-auto w-full px-5 pt-6 sm:px-10 ${isMobile ? "" : "pb-24"} ${fontClass}`}
          style={{
            maxWidth: pageProps.full_width ? "100%" : "var(--cn-editor-max-width)",
          }}
        >
          {/* Hover helper actions: Add Icon / Add Cover */}
          <div className="mb-2 flex items-center gap-2 text-xs text-[var(--cn-text-muted)]">
            <Popover
              trigger={
                <button
                  type="button"
                  className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
                >
                  <Smile size={13} />
                  <span>{pageMeta.icon ? "更换图标" : "添加图标"}</span>
                </button>
              }
              content={(close) => (
                <EmojiPicker
                  autoFocusSearch
                  onSelect={(emoji) => {
                    void handleSetIcon(emoji);
                    close();
                  }}
                  onRemove={
                    pageMeta.icon
                      ? () => {
                          void handleSetIcon(null);
                          close();
                        }
                      : undefined
                  }
                />
              )}
            />

            {!coverCss && (
              <Popover
                trigger={
                  <button
                    type="button"
                    className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
                  >
                    <ImageIcon size={13} />
                    <span>添加封面</span>
                  </button>
                }
                content={(close) => (
                  <div className="w-48 space-y-1.5 p-1.5">
                    {COVER_GRADIENT_PRESETS.map((preset) => (
                      <button
                        key={preset.id}
                        type="button"
                        onClick={() => {
                          void handleSetCover(preset.css);
                          close();
                        }}
                        className="flex w-full items-center gap-2 rounded px-2 py-1 text-xs hover:bg-[var(--cn-bg-hover)]"
                      >
                        <span className="h-4 w-8 rounded" style={{ background: preset.css }} />
                        <span className="text-[var(--cn-text-primary)]">{preset.label}</span>
                      </button>
                    ))}
                  </div>
                )}
              />
            )}
            {!pageProps.read_only_lock && (
              <Popover
                trigger={
                  <button type="button"
                    className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]">
                    <Paperclip size={13} /> 插入媒体
                  </button>
                }
                content={(close) => (
                  <div className="w-64 space-y-1 p-1">
                    {SLASH_MENU_ITEMS.filter(({ id }) => ["image", "file", "video"].includes(id)).map((item) => {
                      const Icon = item.id === "image" ? ImageIcon : item.id === "video" ? FileVideo : Paperclip;
                      return (
                        <button key={item.id} type="button" className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left hover:bg-[var(--cn-bg-hover)]"
                          onClick={() => {
                            const editor = editorRef.current?.getEditor();
                            close();
                            if (editor?.isEditable) item.action(editor);
                          }}>
                          <Icon size={16} className="shrink-0" />
                          <span className="text-sm">
                            {item.label}
                            <span className="block text-xs text-[var(--cn-text-muted)]">{item.description}</span>
                          </span>
                        </button>
                      );
                    })}
                  </div>
                )}
              />
            )}
          </div>

          {/* Icon + Editable Title (with inline Title Emoji insertion) */}
          <div className="mb-3 flex items-center gap-2.5">
            {pageMeta.icon && (
              <Popover
                trigger={
                  <button
                    type="button"
                    title="点击更换页面图标"
                    disabled={pageProps.read_only_lock}
                    className="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg text-3xl leading-none hover:bg-[var(--cn-bg-hover)]"
                  >
                    {pageMeta.icon}
                  </button>
                }
                content={(close) => (
                  <EmojiPicker
                    autoFocusSearch
                    onSelect={(emoji) => {
                      void handleSetIcon(emoji);
                      close();
                    }}
                    onRemove={() => {
                      void handleSetIcon(null);
                      close();
                    }}
                  />
                )}
              />
            )}
            <input
              ref={titleInputRef}
              type="text"
              value={titleDraft}
              disabled={pageProps.read_only_lock}
              onChange={(e) => {
                titleDirty.current = true;
                setTitleDraft(e.target.value);
              }}
              onBlur={() => void commitTitle()}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void commitTitle();
                  editorRef.current?.getEditor()?.commands.focus("start");
                }
              }}
              placeholder="输入页面标题（点击右侧 😊 可在标题中插入 Emoji）..."
              className="min-w-0 flex-1 border-0 bg-transparent text-3xl font-bold tracking-tight text-[var(--cn-text-primary)] outline-none placeholder:text-[var(--cn-text-muted)]"
            />
            {!pageProps.read_only_lock && (
              <Popover
                placement="bottom-end"
                trigger={
                  <IconButton
                    label="在标题中插入 Emoji 表情"
                    size="sm"
                    className="shrink-0 text-[var(--cn-text-muted)] hover:text-[var(--cn-accent)]"
                  >
                    <Smile size={18} />
                  </IconButton>
                }
                content={(close) => (
                  <EmojiPicker
                    autoFocusSearch
                    onSelect={(emoji) => {
                      insertEmojiIntoTitle(emoji);
                      close();
                    }}
                  />
                )}
              />
            )}
          </div>

          <div className="mb-4">
            <PageTimes page={{
              created_at: pageMeta.created_at,
              updated_at: Math.max(pageMeta.updated_at, pageTree.find(node => node.id === pageId)?.updated_at ?? 0),
            }} />
          </div>

          {/* Database Row Properties Panel (shown automatically when this page is a row of a Multi-View Database) */}
          <RowPropertiesHeader
            workspaceId={workspaceId}
            pageId={pageId}
            onNavigateDatabasePage={(dbPageId, title, icon) =>
              openPage({
                workspaceId,
                pageId: dbPageId,
                title,
                icon,
                pane,
              })
            }
          />

          {/* Assigned Tags Pills */}
          {assignedTags.length > 0 && (
            <div className="mb-4 flex flex-wrap items-center gap-1.5">
              {assignedTags.map((tag) => (
                <span
                  key={tag.id}
                  className="inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-xs font-medium"
                  style={{
                    background: `${tag.color}20`,
                    color: tag.color,
                  }}
                >
                  # {tag.name}
                </span>
              ))}
            </div>
          )}

          {/* @cloudnotes/editor BlockEditor */}
          <BlockEditor
            ref={editorRef}
            key={editorVersion}
            workspaceId={workspaceId}
            pageId={pageId}
            blocks={blocks}
            pages={pageTree}
            pageProps={pageProps}
            readOnly={pageProps.read_only_lock || Boolean(draft || conflict)}
            isMobile={isMobile}
            showMobileToolbar={Boolean(mobileToolbarContainer)}
            mobileToolbarContainer={mobileToolbarContainer}
            onMutations={handleMutations}
            shortcuts={workbench?.preferences.shortcuts}
            onDocumentChange={(doc, base, uncertain) => session.edit(doc, base, uncertain)}
            onSaveStateChange={handleSaveState}
            shouldRetry={(err) => parseAppError(err)?.code !== "BlockConflict"}
            onNavigatePage={handleNavigatePage}
            onCreateLinkedPage={handleCreateLinkedPage}
            onUploadFile={handleUploadFile}
            onOpenAttachment={isTauriRuntime() ? setAttachment : undefined}
            resolveMediaUrl={resolveBlobUrl}
            renderPdf={isTauriRuntime() ? undefined : renderWebPdf}
            onFetchBlockPreview={handleFetchBlockPreview}
            onSearchBlocks={handleSearchBlocks}
            onOpenLightbox={(src, caption) => setLightbox({ src, caption })}
            onCopyBlockLink={(_pid, blockId) => {
              const text = `((${blockId}))`;
              const copyFailed = () => pushToast({ title: "请手动复制块引用", description: text, variant: "warning" });
              if (!navigator.clipboard) return copyFailed();
              void navigator.clipboard.writeText(text).then(() => {
                pushToast({ title: "已复制块引用链接", variant: "success" });
              }, copyFailed);
            }}
            onTocChange={handleTocChange}
            renderDatabase={renderEmbeddedDatabase}
            onCreateInlineDatabase={handleCreateInlineDatabase}
          />
        </div>
      </div>

      {/* Keep the toolbar outside the article scroller and reserve its actual height. */}
      {isMobile && <div ref={setMobileToolbarContainer} className="shrink-0" />}

      {/* Standalone Image Lightbox Modal */}
      <SecureMediaPreviewModal
        open={Boolean(lightbox || attachment)}
        onClose={() => { setLightbox(null); setAttachment(null); }}
        attachment={attachment ? {
          id: attachment.attachmentId,
          blob_uri: attachment.blobUri,
          original_name: attachment.originalName,
          mime_type: attachment.mimeType,
          size_bytes: attachment.sizeBytes ?? 0,
        } : null}
        workspaceId={workspaceId}
        standaloneImage={lightbox}
      />
    </div>
  );
}
