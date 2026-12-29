import type { AttachmentMeta } from "@cloudnotes/shared-types";
import { Badge, Button, IconButton, Modal, useToast } from "@cloudnotes/ui";
import {
  AlertTriangle,
  ChevronLeft,
  ChevronRight,
  ExternalLink,
  FileText,
  Film,
  Image as ImageIcon,
  Loader2,
  Music,
  RotateCcw,
  ShieldAlert,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import * as pdfjsLib from "pdfjs-dist";
import React, { useEffect, useRef, useState } from "react";
import { detectMediaCategory, formatBytes, formatDateTime } from "@/lib/format";
import { formatAppError, isTauriRuntime, openAttachmentExternal, resolveBlobUrl } from "@/lib/ipc";
import { SESSION_ENDED, VAULT_LOCKED } from "@/lib/web";
import { pauseOffline } from "@/lib/offline";

// Configure PDF.js worker via Vite asset URL (bundled locally, zero CDN requests)
pdfjsLib.GlobalWorkerOptions.workerSrc = new URL(
  "pdfjs-dist/build/pdf.worker.min.mjs",
  import.meta.url,
).toString();

export interface SecureMediaPreviewModalProps {
  open: boolean;
  onClose: () => void;
  workspaceId: string;
  attachment?: (Pick<AttachmentMeta, "id" | "blob_uri" | "original_name" | "mime_type" | "size_bytes"> &
    Partial<Pick<AttachmentMeta, "created_at">>) | null;
  /** Optional standalone image lightbox mode (e.g., triggered from BlockEditor image click). */
  standaloneImage?: { src: string; caption?: string } | null;
}

export function PdfCanvasReader({ blobUrl }: { blobUrl: string }) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [pdfDoc, setPdfDoc] = useState<pdfjsLib.PDFDocumentProxy | null>(null);
  const [pageNum, setPageNum] = useState(1);
  const [numPages, setNumPages] = useState(0);
  const [scale, setScale] = useState(1.2);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    let loadedDoc: pdfjsLib.PDFDocumentProxy | null = null;

    async function loadPdf() {
      setLoading(true);
      setError(null);
      try {
        const resp = await fetch(blobUrl);
        if (!resp.ok) {
          if (!isTauriRuntime() && resp.status === 401 && !pauseOffline("SESSION_EXPIRED")) window.dispatchEvent(new Event(SESSION_ENDED));
          if (!isTauriRuntime() && resp.status === 423) window.dispatchEvent(new Event(VAULT_LOCKED));
          throw new Error(`HTTP ${resp.status} 无法读取加密流`);
        }
        const buffer = await resp.arrayBuffer();
        if (cancelled) return;
        const task = pdfjsLib.getDocument({ data: new Uint8Array(buffer) });
        loadedDoc = await task.promise;
        if (cancelled) {
          await loadedDoc.destroy();
          return;
        }
        setPdfDoc(loadedDoc);
        setNumPages(loadedDoc.numPages);
        setPageNum(1);
        setLoading(false);
      } catch (err) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : "PDF 解密渲染失败");
          setLoading(false);
        }
      }
    }

    void loadPdf();

    return () => {
      cancelled = true;
      if (loadedDoc) {
        void loadedDoc.destroy();
      }
    };
  }, [blobUrl]);

  useEffect(() => {
    if (!pdfDoc || !canvasRef.current) return;
    let cancelled = false;
    let renderTask: pdfjsLib.RenderTask | null = null;

    async function renderPage() {
      if (!pdfDoc || !canvasRef.current) return;
      try {
        const page = await pdfDoc.getPage(pageNum);
        if (cancelled) return;
        const dpr = window.devicePixelRatio || 1;
        const viewport = page.getViewport({ scale });
        const canvas = canvasRef.current;
        const ctx = canvas.getContext("2d");
        if (!ctx) return;

        canvas.width = Math.floor(viewport.width * dpr);
        canvas.height = Math.floor(viewport.height * dpr);
        canvas.style.width = `${Math.floor(viewport.width)}px`;
        canvas.style.height = `${Math.floor(viewport.height)}px`;

        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        renderTask = page.render({ canvasContext: ctx, viewport });
        await renderTask.promise;
      } catch (err) {
        if (!cancelled && err instanceof Error && err.name !== "RenderingCancelledException") {
          setError(err.message);
        }
      }
    }

    void renderPage();

    return () => {
      cancelled = true;
      if (renderTask) {
        renderTask.cancel();
      }
    };
  }, [pdfDoc, pageNum, scale]);

  if (loading) {
    return (
      <div className="flex h-80 flex-col items-center justify-center gap-2 text-sm text-[var(--cn-text-secondary)]">
        <Loader2 size={24} className="animate-spin text-[var(--cn-accent)]" />
        <span>正在内存中流式解密并渲染 PDF...</span>
      </div>
    );
  }

  if (error) {
    return (
      <div className="flex h-64 flex-col items-center justify-center gap-2 text-center text-sm text-[var(--cn-danger)]">
        <AlertTriangle size={24} />
        <div>PDF 内存预览失败：{error}</div>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] px-3 py-1.5">
        <div className="flex items-center gap-1.5">
          <IconButton
            label="上一页"
            size="sm"
            disabled={pageNum <= 1}
            onClick={() => setPageNum((p) => Math.max(1, p - 1))}
          >
            <ChevronLeft size={16} />
          </IconButton>
          <span className="font-mono text-xs text-[var(--cn-text-primary)]">
            {pageNum} / {numPages}
          </span>
          <IconButton
            label="下一页"
            size="sm"
            disabled={pageNum >= numPages}
            onClick={() => setPageNum((p) => Math.min(numPages, p + 1))}
          >
            <ChevronRight size={16} />
          </IconButton>
        </div>

        <div className="flex items-center gap-1">
          <IconButton
            label="缩小"
            size="sm"
            onClick={() => setScale((s) => Math.max(0.5, Number((s - 0.2).toFixed(1))))}
          >
            <ZoomOut size={15} />
          </IconButton>
          <span className="w-12 text-center font-mono text-xs text-[var(--cn-text-secondary)]">
            {Math.round(scale * 100)}%
          </span>
          <IconButton
            label="放大"
            size="sm"
            onClick={() => setScale((s) => Math.min(3.0, Number((s + 0.2).toFixed(1))))}
          >
            <ZoomIn size={15} />
          </IconButton>
          <IconButton label="重置缩放" size="sm" onClick={() => setScale(1.2)}>
            <RotateCcw size={14} />
          </IconButton>
        </div>
      </div>

      <div className="flex max-h-[60vh] justify-center overflow-auto rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
        <canvas ref={canvasRef} className="rounded shadow-md" />
      </div>
    </div>
  );
}

export function SecureMediaPreviewModal({
  open,
  onClose,
  workspaceId,
  attachment,
  standaloneImage,
}: SecureMediaPreviewModalProps) {
  const { pushToast } = useToast();
  const [zoom, setZoom] = useState(1);
  const [confirmExternalOpen, setConfirmExternalOpen] = useState(false);
  const [openingExternal, setOpeningExternal] = useState(false);

  useEffect(() => {
    setZoom(1);
    setConfirmExternalOpen(false);
  }, [attachment?.id, standaloneImage?.src, open]);

  if (!open || (!attachment && !standaloneImage)) return null;

  const isStandalone = Boolean(standaloneImage && !attachment);
  const category = attachment
    ? detectMediaCategory(attachment.mime_type, attachment.original_name)
    : "image";
  const resolvedUrl = attachment
    ? resolveBlobUrl(attachment.blob_uri)
    : resolveBlobUrl(standaloneImage?.src ?? "");
  const titleText = attachment?.original_name ?? standaloneImage?.caption ?? "加密图片预览";

  const handleConfirmExternalOpen = async () => {
    if (!attachment) return;
    setOpeningExternal(true);
    try {
      const path = await openAttachmentExternal(workspaceId, attachment.id);
      pushToast({
        title: "已调用外部程序打开",
        description: `临时解密路径：${path}（锁屏或退出应用时将自动清理）`,
        variant: "warning",
      });
      setConfirmExternalOpen(false);
    } catch (err) {
      pushToast({
        title: "外部打开失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setOpeningExternal(false);
    }
  };

  return (
    <>
      <Modal
        open={open}
        onClose={onClose}
        size="xl"
        title={
          <div className="flex items-center gap-2 min-w-0">
            {category === "pdf" && <FileText size={16} className="shrink-0 text-[var(--cn-danger)]" />}
            {category === "image" && <ImageIcon size={16} className="shrink-0 text-[var(--cn-accent)]" />}
            {category === "audio" && <Music size={16} className="shrink-0 text-[var(--cn-success)]" />}
            {category === "video" && <Film size={16} className="shrink-0 text-[var(--cn-warning)]" />}
            <span className="truncate">{titleText}</span>
            <Badge variant="success" size="sm">
              {category === "video" ? "视频附件" : isTauriRuntime() ? "零明文内存预览" : "附件预览"}
            </Badge>
          </div>
        }
        footer={
          <div className="flex w-full flex-wrap items-center justify-between gap-2">
            <div className="text-xs text-[var(--cn-text-muted)]">
              {attachment
                ? `${[attachment.mime_type, attachment.size_bytes ? formatBytes(attachment.size_bytes) : null,
                    attachment.created_at ? formatDateTime(attachment.created_at) : null].filter(Boolean).join(" · ")}`
                : isTauriRuntime() ? "端到端加密流式读取" : "图片预览"}
            </div>
            <div className="flex items-center gap-2">
              {!isTauriRuntime() && attachment && (
                <a className="cn-btn cn-btn--secondary cn-btn--sm" href={resolvedUrl}
                  download={attachment.original_name}>下载附件</a>
              )}
              {isTauriRuntime() && !isStandalone && attachment && (
                <Button
                  variant="secondary"
                  size="sm"
                  leftIcon={<ExternalLink size={14} />}
                  onClick={() => setConfirmExternalOpen(true)}
                >
                  用外部程序打开
                </Button>
              )}
              <Button variant="primary" size="sm" onClick={onClose}>
                关闭
              </Button>
            </div>
          </div>
        }
      >
        {category === "image" && (
          <div className="flex flex-col gap-3">
            <div className="flex items-center justify-end gap-1">
              <IconButton
                label="缩小"
                size="sm"
                onClick={() => setZoom((z) => Math.max(0.4, Number((z - 0.25).toFixed(2))))}
              >
                <ZoomOut size={15} />
              </IconButton>
              <span className="w-12 text-center font-mono text-xs text-[var(--cn-text-secondary)]">
                {Math.round(zoom * 100)}%
              </span>
              <IconButton
                label="放大"
                size="sm"
                onClick={() => setZoom((z) => Math.min(3.5, Number((z + 0.25).toFixed(2))))}
              >
                <ZoomIn size={15} />
              </IconButton>
              <IconButton label="重置" size="sm" onClick={() => setZoom(1)}>
                <RotateCcw size={14} />
              </IconButton>
            </div>
            <div className="flex max-h-[62vh] items-center justify-center overflow-auto rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
              <img
                src={resolvedUrl}
                alt={titleText}
                style={{
                  transform: `scale(${zoom})`,
                  transformOrigin: "center center",
                  transition: "transform 120ms ease",
                }}
                className="max-h-[55vh] max-w-full rounded object-contain shadow-sm"
              />
            </div>
          </div>
        )}

        {category === "pdf" && <PdfCanvasReader blobUrl={resolvedUrl} />}

        {category === "audio" && (
          <div className="flex flex-col items-center justify-center gap-4 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-8">
            <div className="flex h-16 w-16 items-center justify-center rounded-2xl bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]">
              <Music size={30} />
            </div>
            <div className="text-sm font-medium text-[var(--cn-text-primary)]">{titleText}</div>
            <audio controls src={resolvedUrl} className="w-full max-w-lg" />
          </div>
        )}

        {(category === "video" || category === "other") && (
          <div className="flex flex-col items-center justify-center gap-3 py-10 text-center">
            {category === "video" ? <Film size={38} className="text-[var(--cn-text-muted)]" /> :
              <FileText size={38} className="text-[var(--cn-text-muted)]" />}
            <div className="text-sm font-medium text-[var(--cn-text-primary)]">
              {category === "video" ? "上传的视频以附件保存" : "暂不支持内置预览此格式文件"}
            </div>
            <p className="max-w-md text-xs text-[var(--cn-text-secondary)]">
              {isTauriRuntime() ? "该文件以 AES-256-GCM 分块流式加密保存在本地保险库中。如需编辑或查看，请点击下方“用外部程序打开”。" : "下载后可在本机查看。下载的文件为明文，请妥善保管。"}
            </p>
          </div>
        )}
      </Modal>

      {/* Explicit Risk Warning Confirmation Modal for External Open */}
      <Modal
        open={confirmExternalOpen}
        onClose={() => setConfirmExternalOpen(false)}
        size="sm"
        title={
          <span className="flex items-center gap-2 text-[var(--cn-warning)]">
            <ShieldAlert size={18} />
            安全风险提示：用外部程序打开
          </span>
        }
        footer={
          <>
            <Button variant="ghost" size="sm" onClick={() => setConfirmExternalOpen(false)}>
              取消
            </Button>
            <Button
              variant="danger"
              size="sm"
              loading={openingExternal}
              onClick={() => void handleConfirmExternalOpen()}
            >
              已知晓风险，继续打开
            </Button>
          </>
        }
      >
        <div className="space-y-2.5 text-xs leading-relaxed text-[var(--cn-text-secondary)]">
          <p className="m-0">
            使用系统外部程序打开{" "}
            <strong className="text-[var(--cn-text-primary)]">
              {attachment?.original_name}
            </strong>{" "}
            将在本机受控临时目录短暂解密出明文副本，超出 CloudNotes 的零明文内存边界。
          </p>
          <p className="m-0">
            第三方软件可能会记录最近打开历史或生成缓存。CloudNotes 将在锁屏与退出时尝试自动覆写并清理临时文件。
          </p>
        </div>
      </Modal>
    </>
  );
}
