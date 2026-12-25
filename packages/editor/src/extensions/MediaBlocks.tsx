import React, { useEffect, useRef, useState } from "react";
import {
  Node,
  NodeViewContent,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  mergeAttributes,
  type NodeViewProps,
} from "@tiptap/react";
import {
  AlignCenter,
  AlignLeft,
  AlignRight,
  Bookmark,
  Database,
  ExternalLink,
  FileAudio,
  FileText,
  FileVideo,
  Image as ImageIcon,
  ListTree,
  Maximize2,
  Paperclip,
  RefreshCw,
  Upload,
} from "lucide-react";
import { extractTocHeadings } from "../codec/blockCodec";
import { useEditorRuntime } from "../context/EditorContext";

function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

// ---------------------------------------------------------------------------
// Image Block (resize / align / caption / lightbox trigger)
// ---------------------------------------------------------------------------

function ImageBlockView({ node, updateAttributes, editor, selected }: NodeViewProps) {
  const { onUploadFile, onOpenLightbox, resolveMediaUrl } = useEditorRuntime();
  const [urlDraft, setUrlDraft] = useState("");
  const fileInputRef = useRef<HTMLInputElement>(null);

  const rawSrc = String(node.attrs.src ?? "");
  const src = resolveMediaUrl?.(rawSrc) ?? rawSrc;
  const width = typeof node.attrs.width === "number" ? node.attrs.width : null;
  const align = (node.attrs.align as "left" | "center" | "right") || "center";
  const caption = String(node.attrs.caption ?? "");

  const handleFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    if (onUploadFile) {
      const res = await onUploadFile(file);
      if (res) {
        updateAttributes({
          attachmentId: res.attachmentId,
          src: res.blobUri,
          caption: caption || res.originalName,
        });
      }
    } else {
      const objectUrl = URL.createObjectURL(file);
      updateAttributes({ src: objectUrl, caption: caption || file.name });
    }
    e.target.value = "";
  };

  const startResize = (e: React.MouseEvent) => {
    if (!editor.isEditable) return;
    e.preventDefault();
    e.stopPropagation();
    const imgEl = (e.currentTarget as HTMLElement).parentElement?.querySelector("img");
    const startWidth = width ?? imgEl?.getBoundingClientRect().width ?? 480;
    const startX = e.clientX;

    const onMove = (ev: MouseEvent) => {
      const next = Math.max(120, Math.min(1200, Math.round(startWidth + (ev.clientX - startX))));
      updateAttributes({ width: next });
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  return (
    <NodeViewWrapper
      className={`cn-media-block cn-media-align--${align} ${selected ? "cn-block-selected" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      {!src ? (
        <div className="cn-media-empty" contentEditable={false}>
          <ImageIcon size={20} />
          <span>插入图片</span>
          <input
            ref={fileInputRef}
            type="file"
            accept="image/*"
            style={{ display: "none" }}
            onChange={(e) => void handleFileChange(e)}
          />
          <button
            type="button"
            className="cn-code-action-btn"
            onClick={() => fileInputRef.current?.click()}
          >
            <Upload size={13} /> 上传加密图片
          </button>
          <input
            type="url"
            className="cn-media-url-input"
            value={urlDraft}
            placeholder="或粘贴图片链接后回车..."
            onChange={(e) => setUrlDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && urlDraft.trim()) {
                e.preventDefault();
                updateAttributes({ src: urlDraft.trim() });
                setUrlDraft("");
              }
            }}
          />
        </div>
      ) : (
        <figure className="cn-image-figure" contentEditable={false}>
          <div className="cn-image-stage" style={width ? { width: `${width}px`, maxWidth: "100%" } : undefined}>
            <img
              src={src}
              alt={caption || "图片"}
              className="cn-image-el"
              onClick={() => onOpenLightbox?.(src, caption)}
            />
            {editor.isEditable && (
              <>
                <div className="cn-image-toolbar">
                  <button
                    type="button"
                    className={`cn-code-action-btn ${align === "left" ? "cn-code-action-btn--active" : ""}`}
                    title="左对齐"
                    onClick={() => updateAttributes({ align: "left" })}
                  >
                    <AlignLeft size={13} />
                  </button>
                  <button
                    type="button"
                    className={`cn-code-action-btn ${align === "center" ? "cn-code-action-btn--active" : ""}`}
                    title="居中"
                    onClick={() => updateAttributes({ align: "center" })}
                  >
                    <AlignCenter size={13} />
                  </button>
                  <button
                    type="button"
                    className={`cn-code-action-btn ${align === "right" ? "cn-code-action-btn--active" : ""}`}
                    title="右对齐"
                    onClick={() => updateAttributes({ align: "right" })}
                  >
                    <AlignRight size={13} />
                  </button>
                  {onOpenLightbox && (
                    <button
                      type="button"
                      className="cn-code-action-btn"
                      title="灯箱放大查看"
                      onClick={() => onOpenLightbox(src, caption)}
                    >
                      <Maximize2 size={13} />
                    </button>
                  )}
                </div>
                <div
                  className="cn-image-resize-handle"
                  title="拖拽缩放图片宽度"
                  onMouseDown={startResize}
                />
              </>
            )}
          </div>
          <figcaption className="cn-image-caption-wrap">
            <input
              type="text"
              className="cn-block-caption-input"
              value={caption}
              readOnly={!editor.isEditable}
              placeholder="添加图片题注..."
              onChange={(e) => updateAttributes({ caption: e.target.value })}
            />
          </figcaption>
        </figure>
      )}
    </NodeViewWrapper>
  );
}

export const ImageBlock = Node.create({
  name: "imageBlock",
  group: "block",
  atom: true,
  selectable: true,

  addAttributes() {
    return {
      attachmentId: { default: null },
      src: { default: "" },
      width: { default: null },
      align: { default: "center" },
      caption: { default: "" },
    };
  },

  parseHTML() {
    return [{ tag: 'figure[data-type="image-block"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["figure", mergeAttributes(HTMLAttributes, { "data-type": "image-block" })];
  },

  addNodeView() {
    return ReactNodeViewRenderer(ImageBlockView);
  },
});

// ---------------------------------------------------------------------------
// Audio / Video / PDF / File Attachment Blocks
// ---------------------------------------------------------------------------

function createMediaAttachmentView(kind: "audio" | "video" | "pdf" | "file") {
  const acceptMap = {
    audio: "audio/*",
    video: "video/*",
    pdf: "application/pdf,.pdf",
    file: "*/*",
  };
  const labelMap = {
    audio: "上传加密音频",
    video: "上传加密视频",
    pdf: "上传加密 PDF",
    file: "上传加密附件",
  };

  return function AttachmentBlockView({ node, updateAttributes, editor, selected }: NodeViewProps) {
    const { onUploadFile, resolveMediaUrl, renderPdf } = useEditorRuntime();
    const inputRef = useRef<HTMLInputElement>(null);
    const rawSrc = String(node.attrs.src ?? "");
    const src = resolveMediaUrl?.(rawSrc) ?? rawSrc;
    const title = String(node.attrs.title ?? node.attrs.originalName ?? "");
    const caption = String(node.attrs.caption ?? "");

    const handleUpload = async (e: React.ChangeEvent<HTMLInputElement>) => {
      const file = e.target.files?.[0];
      if (!file) return;
      if (onUploadFile) {
        const res = await onUploadFile(file);
        if (res) {
          updateAttributes({
            attachmentId: res.attachmentId,
            src: res.blobUri,
            ...(kind === "file"
              ? { originalName: res.originalName, mimeType: res.mimeType, sizeBytes: res.sizeBytes ?? file.size }
              : { title: res.originalName }),
          });
        }
      } else {
        updateAttributes({
          src: URL.createObjectURL(file),
          ...(kind === "file"
            ? { originalName: file.name, mimeType: file.type, sizeBytes: file.size }
            : { title: file.name }),
        });
      }
      e.target.value = "";
    };

    return (
      <NodeViewWrapper
        className={`cn-attachment-block ${selected ? "cn-block-selected" : ""}`}
        data-block-id={node.attrs.blockId}
      >
        <div contentEditable={false}>
          <input
            ref={inputRef}
            type="file"
            accept={acceptMap[kind]}
            style={{ display: "none" }}
            onChange={(e) => void handleUpload(e)}
          />
          {!src ? (
            <div className="cn-media-empty">
              {kind === "audio" && <FileAudio size={18} />}
              {kind === "video" && <FileVideo size={18} />}
              {kind === "pdf" && <FileText size={18} />}
              {kind === "file" && <Paperclip size={18} />}
              <span>{labelMap[kind]}</span>
              {editor.isEditable && (
                <button
                  type="button"
                  className="cn-code-action-btn"
                  onClick={() => inputRef.current?.click()}
                >
                  <Upload size={13} /> 选择文件
                </button>
              )}
            </div>
          ) : kind === "audio" ? (
            <div className="cn-attachment-card">
              <div className="cn-attachment-header">
                <FileAudio size={16} />
                <span>{title || "加密音频"}</span>
              </div>
              <audio controls src={src} style={{ width: "100%", marginTop: 8 }} />
            </div>
          ) : kind === "video" ? (
            <div className="cn-attachment-card">
              <video controls src={src} style={{ width: "100%", maxHeight: 420, borderRadius: 6 }} />
              {caption && <div className="cn-attachment-meta">{caption}</div>}
            </div>
          ) : kind === "pdf" ? (
            <div className="cn-attachment-card">
              <div className="cn-attachment-header">
                <FileText size={16} />
                <span>{title || "PDF 文档"}</span>
                <a
                  href={src}
                  target="_blank"
                  rel="noreferrer"
                  className="cn-code-action-btn"
                  style={{ marginLeft: "auto" }}
                >
                  <ExternalLink size={12} /> {renderPdf ? "下载 PDF" : "新窗口查看"}
                </a>
              </div>
              {renderPdf ? renderPdf(src) : <iframe title={title || "PDF"} src={src} className="cn-pdf-frame" />}
            </div>
          ) : (
            <a href={src} target="_blank" rel="noreferrer" className="cn-file-card"
              download={src.startsWith("/api/blob/") ? node.attrs.originalName : undefined}>
              <Paperclip size={18} />
              <div className="cn-file-card-info">
                <div className="cn-file-card-name">{node.attrs.originalName || "加密文件附件"}</div>
                <div className="cn-file-card-meta">
                  {node.attrs.mimeType || "file"} {formatBytes(Number(node.attrs.sizeBytes || 0))}
                </div>
              </div>
              <ExternalLink size={14} />
            </a>
          )}
        </div>
      </NodeViewWrapper>
    );
  };
}

export const AudioBlock = Node.create({
  name: "audioBlock",
  group: "block",
  atom: true,
  selectable: true,
  addAttributes() {
    return { attachmentId: { default: null }, src: { default: "" }, title: { default: "" }, caption: { default: "" } };
  },
  parseHTML() {
    return [{ tag: 'div[data-type="audio-block"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "audio-block" })];
  },
  addNodeView() {
    return ReactNodeViewRenderer(createMediaAttachmentView("audio"));
  },
});

export const VideoBlock = Node.create({
  name: "videoBlock",
  group: "block",
  atom: true,
  selectable: true,
  addAttributes() {
    return { attachmentId: { default: null }, src: { default: "" }, title: { default: "" }, caption: { default: "" } };
  },
  parseHTML() {
    return [{ tag: 'div[data-type="video-block"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "video-block" })];
  },
  addNodeView() {
    return ReactNodeViewRenderer(createMediaAttachmentView("video"));
  },
});

export const PdfBlock = Node.create({
  name: "pdfBlock",
  group: "block",
  atom: true,
  selectable: true,
  addAttributes() {
    return { attachmentId: { default: null }, src: { default: "" }, title: { default: "PDF 文档" }, caption: { default: "" } };
  },
  parseHTML() {
    return [{ tag: 'div[data-type="pdf-block"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "pdf-block" })];
  },
  addNodeView() {
    return ReactNodeViewRenderer(createMediaAttachmentView("pdf"));
  },
});

export const FileBlock = Node.create({
  name: "fileBlock",
  group: "block",
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      attachmentId: { default: null },
      src: { default: "" },
      originalName: { default: "未命名文件" },
      mimeType: { default: "application/octet-stream" },
      sizeBytes: { default: 0 },
    };
  },
  parseHTML() {
    return [{ tag: 'div[data-type="file-block"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "file-block" })];
  },
  addNodeView() {
    return ReactNodeViewRenderer(createMediaAttachmentView("file"));
  },
});

// ---------------------------------------------------------------------------
// Bookmark Block
// ---------------------------------------------------------------------------

function BookmarkBlockView({ node, updateAttributes, editor, selected }: NodeViewProps) {
  const url = String(node.attrs.url ?? "");
  const title = String(node.attrs.title ?? "");
  const description = String(node.attrs.description ?? "");
  const [draftUrl, setDraftUrl] = useState(url);

  return (
    <NodeViewWrapper
      className={`cn-bookmark-block ${selected ? "cn-block-selected" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      <div contentEditable={false}>
        {!url ? (
          <div className="cn-media-empty">
            <Bookmark size={16} />
            <input
              type="url"
              className="cn-media-url-input"
              value={draftUrl}
              placeholder="输入网页链接，如 https://example.com，回车确认"
              onChange={(e) => setDraftUrl(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && draftUrl.trim()) {
                  e.preventDefault();
                  const clean = draftUrl.trim();
                  updateAttributes({ url: clean, title: title || clean });
                }
              }}
            />
          </div>
        ) : (
          <a href={url} target="_blank" rel="noreferrer" className="cn-bookmark-card">
            <div className="cn-bookmark-main">
              <div className="cn-bookmark-title">{title || url}</div>
              {description && <div className="cn-bookmark-desc">{description}</div>}
              <div className="cn-bookmark-url">
                <Bookmark size={12} />
                <span>{url}</span>
              </div>
            </div>
            <ExternalLink size={15} style={{ flexShrink: 0, color: "var(--cn-text-muted)" }} />
          </a>
        )}
        {url && editor.isEditable && (
          <div className="cn-bookmark-edit-row">
            <input
              type="text"
              className="cn-block-caption-input"
              value={title}
              placeholder="书签标题..."
              onChange={(e) => updateAttributes({ title: e.target.value })}
            />
          </div>
        )}
      </div>
    </NodeViewWrapper>
  );
}

export const BookmarkBlock = Node.create({
  name: "bookmarkBlock",
  group: "block",
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      url: { default: "" },
      title: { default: "" },
      description: { default: "" },
      faviconBlobId: { default: null },
      faviconUrl: { default: null },
    };
  },
  parseHTML() {
    return [{ tag: 'div[data-type="bookmark-block"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "bookmark-block" })];
  },
  addNodeView() {
    return ReactNodeViewRenderer(BookmarkBlockView);
  },
});

// ---------------------------------------------------------------------------
// TOC Block (auto-updating in-page table of contents)
// ---------------------------------------------------------------------------

function TocBlockView({ node, editor, selected }: NodeViewProps) {
  const maxLevel = Number(node.attrs.maxLevel ?? 3);
  const [headings, setHeadings] = useState(() => extractTocHeadings(editor.getJSON()));

  useEffect(() => {
    const sync = () => {
      setHeadings(extractTocHeadings(editor.getJSON()).filter((h) => h.level <= maxLevel));
    };
    sync();
    editor.on("update", sync);
    return () => {
      editor.off("update", sync);
    };
  }, [editor, maxLevel]);

  const scrollToHeading = (blockId: string) => {
    const el = document.querySelector(`[data-block-id="${blockId}"]`);
    if (el) {
      el.scrollIntoView({ behavior: "smooth", block: "center" });
    }
  };

  return (
    <NodeViewWrapper
      className={`cn-toc-block ${selected ? "cn-block-selected" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      <div contentEditable={false}>
        <div className="cn-toc-title">
          <ListTree size={14} /> 页内目录
        </div>
        {headings.length === 0 ? (
          <div className="cn-toc-empty">添加标题（H1 - H3）后将自动生成目录</div>
        ) : (
          <ul className="cn-toc-list">
            {headings.map((h, idx) => (
              <li
                key={`${h.blockId}-${idx}`}
                className={`cn-toc-item cn-toc-level-${h.level}`}
              >
                <button
                  type="button"
                  className="cn-toc-link"
                  onClick={() => scrollToHeading(h.blockId)}
                >
                  {h.text || "无标题"}
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </NodeViewWrapper>
  );
}

export const TocBlock = Node.create({
  name: "tocBlock",
  group: "block",
  atom: true,
  selectable: true,
  addAttributes() {
    return { maxLevel: { default: 3 } };
  },
  parseHTML() {
    return [{ tag: 'div[data-type="toc-block"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "toc-block" })];
  },
  addNodeView() {
    return ReactNodeViewRenderer(TocBlockView);
  },
});

// ---------------------------------------------------------------------------
// Synced Block
// ---------------------------------------------------------------------------

function SyncedBlockView({ node, selected }: NodeViewProps) {
  const sourceBlockId = node.attrs.sourceBlockId as string | null;

  return (
    <NodeViewWrapper
      className={`cn-synced-block ${selected ? "cn-block-selected" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      <div className="cn-synced-badge" contentEditable={false}>
        <RefreshCw size={11} />
        <span>{sourceBlockId ? `同步引用块 (${sourceBlockId.slice(0, 8)})` : "同步源块"}</span>
      </div>
      <NodeViewContent className="cn-synced-content" />
    </NodeViewWrapper>
  );
}

export const SyncedBlock = Node.create({
  name: "syncedBlock",
  group: "block",
  content: "block+",
  defining: true,
  addAttributes() {
    return {
      sourceBlockId: {
        default: null,
        parseHTML: (el) => el.getAttribute("data-source-block-id") || null,
        renderHTML: (attrs) =>
          attrs.sourceBlockId ? { "data-source-block-id": attrs.sourceBlockId } : {},
      },
    };
  },
  parseHTML() {
    return [{ tag: 'div[data-type="synced-block"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "synced-block" }), 0];
  },
  addNodeView() {
    return ReactNodeViewRenderer(SyncedBlockView);
  },
});

// ---------------------------------------------------------------------------
// Subpage Ref Block
// ---------------------------------------------------------------------------

function SubpageRefView({ node, selected }: NodeViewProps) {
  const { pages, onNavigatePage } = useEditorRuntime();
  const targetPageId = String(node.attrs.targetPageId ?? "");
  const page = pages.find((p) => p.id === targetPageId);
  const isDeleted = !page || page.is_deleted;

  return (
    <NodeViewWrapper
      className={`cn-subpage-ref ${isDeleted ? "cn-subpage-ref--deleted" : ""} ${selected ? "cn-block-selected" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      <button
        type="button"
        contentEditable={false}
        className="cn-subpage-ref-btn"
        disabled={isDeleted}
        onClick={() => {
          if (!isDeleted) onNavigatePage?.(targetPageId);
        }}
      >
        <span className="cn-subpage-ref-icon">{page?.icon || "📄"}</span>
        <span className="cn-subpage-ref-title">{page?.title || "已删除的子页面"}</span>
      </button>
    </NodeViewWrapper>
  );
}

export const SubpageRefBlock = Node.create({
  name: "subpageRef",
  group: "block",
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      targetPageId: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-target-page-id") || "",
        renderHTML: (attrs) => ({ "data-target-page-id": attrs.targetPageId }),
      },
    };
  },
  parseHTML() {
    return [{ tag: 'div[data-type="subpage-ref"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "subpage-ref" })];
  },
  addNodeView() {
    return ReactNodeViewRenderer(SubpageRefView);
  },
});

// ---------------------------------------------------------------------------
// Embedded Multi-View Database Block (`database_ref`)
// ---------------------------------------------------------------------------

function DatabaseRefBlockView({ node, updateAttributes, editor, selected }: NodeViewProps) {
  const { renderDatabase, onCreateInlineDatabase } = useEditorRuntime();
  const [creating, setCreating] = useState(false);
  const databaseId = String(node.attrs.databaseId ?? "");
  const viewId = node.attrs.viewId ? String(node.attrs.viewId) : null;

  const handleInitInline = async () => {
    if (!onCreateInlineDatabase || creating) return;
    setCreating(true);
    try {
      const created = await onCreateInlineDatabase(
        node.attrs.title ? String(node.attrs.title) : "内联多维表",
      );
      if (created) {
        updateAttributes({
          databaseId: created.databaseId,
          title: created.title,
        });
      }
    } finally {
      setCreating(false);
    }
  };

  if (databaseId && renderDatabase) {
    return (
      <NodeViewWrapper
        className={`cn-database-ref-embedded ${selected ? "cn-block-selected" : ""}`}
        data-block-id={node.attrs.blockId}
      >
        <div contentEditable={false} style={{ margin: "12px 0" }}>
          {renderDatabase(databaseId, viewId)}
        </div>
      </NodeViewWrapper>
    );
  }

  return (
    <NodeViewWrapper
      className={`cn-database-ref-placeholder ${selected ? "cn-block-selected" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      <div contentEditable={false} className="cn-database-ref-inner">
        <Database size={16} />
        <div style={{ flex: 1 }}>
          <div style={{ fontWeight: 500, fontSize: 13 }}>
            {node.attrs.title || "多维表格"}
          </div>
          <div style={{ fontSize: 11.5, color: "var(--cn-text-muted)" }}>
            {databaseId
              ? `关联多维表 ID: ${databaseId}`
              : "尚未绑定多维表数据源，点击右侧按钮立即初始化内联多维表。"}
          </div>
        </div>
        {!databaseId && editor.isEditable && onCreateInlineDatabase && (
          <button
            type="button"
            className="cn-code-action-btn"
            disabled={creating}
            onClick={() => void handleInitInline()}
          >
            {creating ? "创建中..." : "初始化多维表"}
          </button>
        )}
      </div>
    </NodeViewWrapper>
  );
}

export const DatabaseRefBlock = Node.create({
  name: "databaseRef",
  group: "block",
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      databaseId: { default: "" },
      viewId: { default: null },
      title: { default: null },
    };
  },
  parseHTML() {
    return [{ tag: 'div[data-type="database-ref"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "database-ref" })];
  },
  addNodeView() {
    return ReactNodeViewRenderer(DatabaseRefBlockView);
  },
});
