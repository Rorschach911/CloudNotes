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
  Play,
  Image as ImageIcon,
  ListTree,
  Maximize2,
  Paperclip,
  RefreshCw,
  Upload,
} from "lucide-react";
import { extractTocHeadings } from "../codec/blockCodec";
import { isUploadedVideo, uploadedMediaNode, videoAttachment, videoSource } from "../utils/media";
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
  const [error, setError] = useState("");
  const fileInputRef = useRef<HTMLInputElement>(null);

  const rawSrc = String(node.attrs.src ?? "");
  const src = resolveMediaUrl?.(rawSrc) ?? rawSrc;
  const width = typeof node.attrs.width === "number" ? node.attrs.width : null;
  const align = (node.attrs.align as "left" | "center" | "right") || "center";
  const caption = String(node.attrs.caption ?? "");

  const handleFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file || !editor.isEditable) return;
    setError("");
    if (!file.type.startsWith("image/")) {
      setError("请选择图片文件，视频请使用文件附件。");
      return;
    }
    if (!onUploadFile) return;
    const result = await onUploadFile(file);
    if (result && !editor.isDestroyed && editor.isEditable) {
      if (uploadedMediaNode(result).type !== "imageBlock") {
        setError("无法显示此图片，请使用文件附件。");
        return;
      }
      updateAttributes({ attachmentId: result.attachmentId, src: result.blobUri, caption: caption || result.originalName });
    }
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
          <span>正文图片</span>
          {editor.isEditable && onUploadFile && (
            <>
              <input ref={fileInputRef} type="file" accept="image/*" hidden
                onChange={(e) => void handleFileChange(e)} />
              <button type="button" className="cn-code-action-btn" onClick={() => fileInputRef.current?.click()}>
                <Upload size={13} /> 选择图片
              </button>
              <span>如需按文件保存，请使用「文件附件」</span>
              {error && <span role="alert" className="cn-media-error">{error}</span>}
            </>
          )}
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

function FileCard({ attrs }: { attrs: Record<string, unknown> }) {
  const { resolveMediaUrl, onOpenAttachment } = useEditorRuntime();
  const file = {
    attachmentId: String(attrs.attachmentId ?? ""),
    blobUri: String(attrs.src ?? ""),
    originalName: String(attrs.originalName || "加密文件附件"),
    mimeType: String(attrs.mimeType || "application/octet-stream"),
    sizeBytes: Number(attrs.sizeBytes || 0),
  };
  const src = resolveMediaUrl?.(file.blobUri) ?? file.blobUri;
  const info = (
    <>
      <Paperclip size={18} />
      <span className="cn-file-card-info">
        <span className="cn-file-card-name">{file.originalName}</span>
        <span className="cn-file-card-meta">
          {file.mimeType} {formatBytes(file.sizeBytes)}
          {attrs.caption && attrs.caption !== file.originalName ? " · " + String(attrs.caption) : ""}
        </span>
      </span>
      <ExternalLink size={14} />
    </>
  );
  if (onOpenAttachment && file.attachmentId) {
    return (
      <button type="button" className="cn-file-card" title="查看附件"
        onClick={() => onOpenAttachment(file)}>{info}</button>
    );
  }
  return (
    <a className="cn-file-card" href={src} download={file.originalName}
      title="下载附件" rel="noreferrer">{info}</a>
  );
}

function createMediaAttachmentView(kind: "audio" | "pdf" | "file") {
  const acceptMap = { audio: "audio/*", pdf: "application/pdf,.pdf", file: "*/*" };
  const labelMap = { audio: "上传加密音频", pdf: "上传加密 PDF", file: "文件附件（可选图片、视频等）" };

  return function AttachmentBlockView({ node, updateAttributes, editor, selected }: NodeViewProps) {
    const { onUploadFile, resolveMediaUrl, renderPdf } = useEditorRuntime();
    const inputRef = useRef<HTMLInputElement>(null);
    const [error, setError] = useState("");
    const rawSrc = String(node.attrs.src ?? "");
    const src = resolveMediaUrl?.(rawSrc) ?? rawSrc;
    const title = String(node.attrs.title ?? "");

    const handleUpload = async (e: React.ChangeEvent<HTMLInputElement>) => {
      const file = e.target.files?.[0];
      e.target.value = "";
      if (!file || !onUploadFile || !editor.isEditable) return;
      setError("");
      if ((kind === "pdf" && file.type !== "application/pdf" && !/\.pdf$/i.test(file.name)) ||
          (kind === "audio" && !file.type.startsWith("audio/"))) {
        setError("文件类型不匹配，请使用文件附件。");
        return;
      }
      const result = await onUploadFile(file);
      if (!result || editor.isDestroyed || !editor.isEditable) return;
      const media = uploadedMediaNode(result, kind === "file");
      if (media.type !== node.type.name) {
        setError("文件类型不匹配，请使用文件附件。");
        return;
      }
      updateAttributes({ ...media.attrs, blockId: node.attrs.blockId });
    };

    return (
      <NodeViewWrapper
        className={`cn-attachment-block ${selected ? "cn-block-selected" : ""}`}
        data-block-id={node.attrs.blockId}
      >
        <div contentEditable={false}>
          {!src ? (
            <div className="cn-media-empty">
              {kind === "audio" && <FileAudio size={18} />}
              {kind === "pdf" && <FileText size={18} />}
              {kind === "file" && <Paperclip size={18} />}
              <span>{labelMap[kind]}</span>
              {editor.isEditable && onUploadFile && (
                <>
                  <input ref={inputRef} type="file" accept={acceptMap[kind]} hidden
                    onChange={(e) => void handleUpload(e)} />
                  <button type="button" className="cn-code-action-btn" onClick={() => inputRef.current?.click()}>
                    <Upload size={13} /> 选择文件
                  </button>
                  {error && <span role="alert" className="cn-media-error">{error}</span>}
                </>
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
          ) : kind === "pdf" ? (
            <div className="cn-attachment-card">
              <div className="cn-attachment-header">
                <FileText size={16} />
                <span>{title || "PDF 文档"}</span>
                <a href={src} target="_blank" rel="noreferrer" className="cn-code-action-btn"
                  style={{ marginLeft: "auto" }}>
                  <ExternalLink size={12} /> {renderPdf ? "下载 PDF" : "新窗口查看"}
                </a>
              </div>
              {renderPdf ? renderPdf(src) : <iframe title={title || "PDF"} src={src} className="cn-pdf-frame" />}
            </div>
          ) : <FileCard attrs={node.attrs} />}
        </div>
      </NodeViewWrapper>
    );
  };
}

function VideoBlockView({ node, updateAttributes, editor, selected }: NodeViewProps) {
  const src = String(node.attrs.src ?? "");
  const source = videoSource(src);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(src);
  const [error, setError] = useState("");
  const [loaded, setLoaded] = useState("");
  const title = String(node.attrs.title || "视频链接");
  const caption = String(node.attrs.caption || "");
  const submit = () => {
    const next = draft.trim();
    if (!videoSource(next)) {
      setError("请使用 HTTP 或 HTTPS 视频直链，或完整的哔哩哔哩、YouTube、Vimeo 视频链接。");
      return;
    }
    updateAttributes({ src: next, attachmentId: null });
    setLoaded("");
    setEditing(false);
    setError("");
  };

  return (
    <NodeViewWrapper className={`cn-attachment-block ${selected ? "cn-block-selected" : ""}`}
      data-block-id={node.attrs.blockId}>
      <div contentEditable={false}>
        {isUploadedVideo(node.attrs) ? (
          <FileCard attrs={videoAttachment(node.attrs)} />
        ) : (!source || editing) && editor.isEditable ? (
          <div className="cn-media-empty">
            <FileVideo size={18} /> 视频链接
            <input type="url" className="cn-media-url-input" aria-label="视频链接"
              value={draft} placeholder="视频直链、哔哩哔哩、YouTube、Vimeo"
              onChange={(event) => { setDraft(event.target.value); setError(""); }}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  submit();
                }
              }} />
            <button type="button" className="cn-code-action-btn" onClick={submit}>插入视频</button>
            {source && <button type="button" className="cn-code-action-btn"
              onClick={() => { setEditing(false); setError(""); }}>取消</button>}
            <span className={error ? "cn-media-error" : "cn-media-hint"} role={error ? "alert" : undefined}>
              {error || "本地视频请通过「文件附件」上传"}
            </span>
          </div>
        ) : source ? (
          <div className="cn-attachment-card">
            <div className="cn-attachment-header">
              <FileVideo size={16} />
              <span className="cn-video-title">{title} · {new URL(src).hostname}</span>
              {editor.isEditable && <button type="button" className="cn-code-action-btn"
                onClick={() => { setDraft(src); setEditing(true); setError(""); }}>修改链接</button>}
              <a href={src} target="_blank" rel="noopener noreferrer" className="cn-code-action-btn"
                title="打开原链接" aria-label="打开原链接"><ExternalLink size={13} /></a>
            </div>
            {source.type === "direct" ? (
              <video key={src} className="cn-video-player" controls playsInline preload="none"
                src={source.url} onError={() => setError("无法播放，请检查视频格式或打开原链接。")}
                onPlaying={() => setError("")} />
            ) : loaded === src ? (
              <iframe title={title} className="cn-video-player" src={source.url}
                allow="fullscreen; picture-in-picture; encrypted-media" allowFullScreen
                sandbox="allow-scripts allow-same-origin allow-presentation"
                referrerPolicy="strict-origin" />
            ) : (
              <button type="button" className="cn-video-load" onClick={() => setLoaded(src)}>
                <Play size={18} /> 加载外部视频
              </button>
            )}
            {error && <span role="alert" className="cn-media-error">{error}</span>}
            {caption && <div className="cn-attachment-meta">{caption}</div>}
          </div>
        ) : <div className="cn-media-empty">视频链接不可用</div>}
      </div>
    </NodeViewWrapper>
  );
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
    return ReactNodeViewRenderer(VideoBlockView);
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
      caption: { default: "" },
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
