import type { QuickCaptureTarget } from "@cloudnotes/shared-types";
import { Button, Modal, useToast } from "@cloudnotes/ui";
import { Calendar, FileInput, Inbox, ScanText, Send, Sparkles } from "lucide-react";
import { nativeOcr, readClip, recognizeImage, supportsOcr } from "@/lib/capture";
import React, { useEffect, useRef, useState } from "react";
import { emitPageBlocksSynced } from "@/lib/editorRegistry";
import { formatAppError, isTauriRuntime, quickCaptureAppend } from "@/lib/ipc";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export function QuickCaptureModal() {
  const { pushToast } = useToast();
  const open = useUiStore((s) => s.quickCaptureOpen);
  const setOpen = useUiStore((s) => s.setQuickCaptureOpen);
  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const loadPageTree = useWorkspaceStore((s) => s.loadPageTree);
  const openPage = useTabsStore((s) => s.openPage);

  const [target, setTarget] = useState<QuickCaptureTarget>("inbox");
  const [text, setText] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [importing, setImporting] = useState(false);
  const [language, setLanguage] = useState("auto");
  const clipRef = useRef<HTMLInputElement>(null);
  const imageRef = useRef<HTMLInputElement>(null);
  const importId = useRef(0);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    setImporting(false);
    const timer = open ? setTimeout(() => textareaRef.current?.focus(), 30) : undefined;
    return () => { importId.current++; clearTimeout(timer); };
  }, [open, activeWorkspaceId]);

  const importFile = async (input: HTMLInputElement, image: boolean) => {
    const file = input.files?.[0];
    input.value = "";
    if (!file || importing || submitting) return;
    const id = ++importId.current;
    setImporting(true);
    try {
      const content = image ? await recognizeImage(file, language) : await readClip(file);
      if (id !== importId.current) return;
      setText(current => current.trim() ? current + "\n\n" + content : content);
      textareaRef.current?.focus();
    } catch (err) {
      if (id === importId.current) pushToast({
        title: image ? "图片识别失败" : "剪藏导入失败", description: formatAppError(err), variant: "error",
      });
    } finally {
      if (id === importId.current) setImporting(false);
    }
  };

  const handleSubmit = async () => {
    if (!text.trim() || submitting || importing) return;
    setSubmitting(true);
    try {
      const res = await quickCaptureAppend({
        workspace_id: activeWorkspaceId,
        target,
        text: text.trim(),
      });
      setText("");
      setOpen(false);
      if (res.queued_blind) {
        pushToast({
          title: "已加密存入盲投队列",
          description: "解锁后将自动合并至目标笔记。",
          variant: "success",
        });
      } else {
        if (activeWorkspaceId) {
          await loadPageTree(activeWorkspaceId);
          if (res.page_id) {
            if (!isTauriRuntime()) {
              emitPageBlocksSynced({
                workspace_id: activeWorkspaceId, page_id: res.page_id, hlc: "",
                updated_block_ids: res.block_id ? [res.block_id] : [], source: "quick_capture",
              });
            }
            openPage({
              workspaceId: activeWorkspaceId,
              pageId: res.page_id,
              title: target === "daily_note" ? "每日笔记" : "收件箱",
              blockId: res.block_id ?? null,
            });
          }
        }
        pushToast({
          title: target === "daily_note" ? "已追加至每日笔记" : "已追加至收件箱",
          variant: "success",
        });
      }
    } catch (err) {
      pushToast({
        title: "速记写入失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Modal
      open={open}
      onClose={() => setOpen(false)}
      size="md"
      title={
        <span className="flex items-center gap-2">
          <Sparkles size={16} className="text-[var(--cn-accent)]" />
          快速速记 (Quick Capture)
        </span>
      }
      footer={
        <div className="flex w-full items-center justify-between">
          <span className="text-[11px] text-[var(--cn-text-muted)]">
            按 Ctrl + Enter 快速保存
          </span>
          <div className="flex items-center gap-2">
            <Button variant="ghost" size="sm" onClick={() => setOpen(false)}>
              取消
            </Button>
            <Button
              variant="primary"
              size="sm"
              loading={submitting}
              disabled={!text.trim() || importing}
              leftIcon={<Send size={13} />}
              onClick={() => void handleSubmit()}
            >
              保存速记
            </Button>
          </div>
        </div>
      }
    >
      <div className="space-y-3">
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setTarget("inbox")}
            className={`flex items-center gap-1.5 rounded-lg border px-3 py-1.5 text-xs font-medium transition-colors ${
              target === "inbox"
                ? "border-[var(--cn-accent)] bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]"
                : "border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] text-[var(--cn-text-secondary)]"
            }`}
          >
            <Inbox size={14} /> 收件箱 (Inbox)
          </button>
          <button
            type="button"
            onClick={() => setTarget("daily_note")}
            className={`flex items-center gap-1.5 rounded-lg border px-3 py-1.5 text-xs font-medium transition-colors ${
              target === "daily_note"
                ? "border-[var(--cn-accent)] bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]"
                : "border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] text-[var(--cn-text-secondary)]"
            }`}
          >
            <Calendar size={14} /> 每日笔记 (Daily Note)
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-1">
          <input hidden type="file" ref={clipRef} accept=".cnclip" onChange={e => void importFile(e.target, false)} />
          <Button size="sm" variant="secondary" disabled={submitting || importing}
            leftIcon={<FileInput size={14} />} onClick={() => clipRef.current?.click()}>导入剪藏</Button>
          {supportsOcr() && <>
            <input hidden type="file" ref={imageRef} accept="image/png,image/jpeg,image/webp,image/bmp"
              onChange={e => void importFile(e.target, true)} />
            <Button size="sm" variant="secondary" disabled={submitting || importing} leftIcon={<ScanText size={14} />}
              onClick={() => imageRef.current?.click()} title="图片只在本机识别，保存前可编辑文字">图片识字</Button>
            {nativeOcr() && <select aria-label="识别语言" className="rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-app)] p-1 text-xs"
              value={language} onChange={e => setLanguage(e.target.value)}>
              <option value="auto">系统语言</option>
              <option value="zh-Hans">简体中文</option>
              <option value="en-US">英语</option>
            </select>}
          </>}
          {importing && <span role="status" className="text-xs text-[var(--cn-text-muted)]">正在本机处理…</span>}
        </div>
        <textarea
          ref={textareaRef}
          rows={5}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
              e.preventDefault();
              void handleSubmit();
            }
          }}
          placeholder="记录灵感、待办事项或临时摘录..."
          className="w-full resize-none rounded-xl border border-[var(--cn-border-strong)] bg-[var(--cn-bg-elevated)] p-3 text-sm leading-relaxed text-[var(--cn-text-primary)] outline-none focus:border-[var(--cn-accent)]"
        />
      </div>
    </Modal>
  );
}
