import React, { useEffect, useRef, useState } from "react";
import { BubbleMenu, type Editor } from "@tiptap/react";
import { copyStyle, paintStyle, runEditorAction, selectedBlocks } from "../utils/editorActions";
import { HighlightColorPicker, getHighlightBgVar, getTextColorVar } from "@cloudnotes/ui";
import {
  Bold,
  Code,
  FileSymlink,
  Italic,
  Link2,
  Palette,
  Paintbrush,
  Layers,
  Strikethrough,
  Underline as UnderlineIcon,
} from "lucide-react";

export interface FloatingBubbleMenuProps {
  editor: Editor;
  onConvertSelectionToPageLink?: (selectedText: string) => Promise<void> | void;
}

export function FloatingBubbleMenu({
  editor,
  onConvertSelectionToPageLink,
}: FloatingBubbleMenuProps) {
  const [linkOpen, setLinkOpen] = useState(false);
  const [linkUrl, setLinkUrl] = useState("");
  const [colorOpen, setColorOpen] = useState(false);
  const [blocksOpen, setBlocksOpen] = useState(false);
  const [style, setStyle] = useState<ReturnType<typeof copyStyle> | null>(null);
  const bubbleRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!linkOpen && !colorOpen && !blocksOpen) return;
    const handleOutside = (e: MouseEvent) => {
      if (bubbleRef.current && !bubbleRef.current.contains(e.target as Node)) {
        setLinkOpen(false);
        setColorOpen(false);
        setBlocksOpen(false);
      }
    };
    document.addEventListener("mousedown", handleOutside, true);
    return () => document.removeEventListener("mousedown", handleOutside, true);
  }, [linkOpen, colorOpen, blocksOpen]);

  const applyLink = () => {
    const trimmed = linkUrl.trim();
    if (!trimmed) {
      editor.chain().focus().unsetLink().run();
    } else {
      const href = /^https?:\/\/|^mailto:/i.test(trimmed) ? trimmed : `https://${trimmed}`;
      editor.chain().focus().extendMarkRange("link").setLink({ href }).run();
    }
    setLinkOpen(false);
    setLinkUrl("");
  };

  const handleConvertToLink = async () => {
    const { from, to } = editor.state.selection;
    const text = editor.state.doc.textBetween(from, to, " ").trim();
    if (!text) return;
    if (onConvertSelectionToPageLink) {
      await onConvertSelectionToPageLink(text);
    }
  };

  return (
    <BubbleMenu
      editor={editor}
      tippyOptions={{ duration: 120, placement: "top" }}
      shouldShow={({ editor: ed, state }) => {
        if (!ed.isEditable) return false;
        if (state.selection.empty) return false;
        if (ed.isActive("codeBlock")) return false;
        return true;
      }}
      className="cn-bubble-menu"
    >
      <div ref={bubbleRef}>
      <div className="cn-bubble-row" onMouseDown={(e) => e.preventDefault()}>
        <button
          type="button"
          className={`cn-bubble-btn ${editor.isActive("bold") ? "cn-bubble-btn--active" : ""}`}
          title="加粗 (Ctrl+B)"
          onClick={() => editor.chain().focus().toggleBold().run()}
        >
          <Bold size={14} />
        </button>
        <button
          type="button"
          className={`cn-bubble-btn ${editor.isActive("italic") ? "cn-bubble-btn--active" : ""}`}
          title="斜体 (Ctrl+I)"
          onClick={() => editor.chain().focus().toggleItalic().run()}
        >
          <Italic size={14} />
        </button>
        <button
          type="button"
          className={`cn-bubble-btn ${editor.isActive("underline") ? "cn-bubble-btn--active" : ""}`}
          title="下划线 (Ctrl+U)"
          onClick={() => editor.chain().focus().toggleUnderline().run()}
        >
          <UnderlineIcon size={14} />
        </button>
        <button
          type="button"
          className={`cn-bubble-btn ${editor.isActive("strike") ? "cn-bubble-btn--active" : ""}`}
          title="删除线"
          onClick={() => editor.chain().focus().toggleStrike().run()}
        >
          <Strikethrough size={14} />
        </button>
        <button
          type="button"
          className={`cn-bubble-btn ${editor.isActive("code") ? "cn-bubble-btn--active" : ""}`}
          title="行内代码"
          onClick={() => editor.chain().focus().toggleCode().run()}
        >
          <Code size={14} />
        </button>

        <span className="cn-bubble-sep" />

        <button
          type="button"
          className={`cn-bubble-btn ${editor.isActive("link") || linkOpen ? "cn-bubble-btn--active" : ""}`}
          title="超链接"
          onClick={() => {
            setColorOpen(false);
            setBlocksOpen(false);
            setLinkUrl(String(editor.getAttributes("link").href || ""));
            setLinkOpen((v) => !v);
          }}
        >
          <Link2 size={14} />
        </button>

        <button
          type="button"
          className={`cn-bubble-btn ${colorOpen ? "cn-bubble-btn--active" : ""}`}
          title="文字颜色与 Wolai 高亮"
          onClick={() => {
            setLinkOpen(false);
            setBlocksOpen(false);
            setColorOpen((v) => !v);
          }}
        >
          <Palette size={14} />
        </button>

        <button
          type="button"
          className={`cn-bubble-btn ${style ? "cn-bubble-btn--active" : ""}`}
          title={style ? "应用格式到当前选区" : "格式刷：复制样式，选择目标文字后再次点击"}
          aria-pressed={Boolean(style)}
          onClick={() => {
            if (style) paintStyle(editor, style);
            setStyle(style ? null : copyStyle(editor));
          }}
        >
          <Paintbrush size={14} />
        </button>
        <button
          type="button"
          className="cn-bubble-btn"
          title="操作选区涉及的顶层块"
          onClick={() => { setLinkOpen(false); setColorOpen(false); setBlocksOpen(v => !v); }}
        >
          <Layers size={14} />
        </button>
        {onConvertSelectionToPageLink && (
          <button
            type="button"
            className="cn-bubble-btn"
            title="转为 [[ 页面双链"
            onClick={() => void handleConvertToLink()}
          >
            <FileSymlink size={14} />
          </button>
        )}
      </div>

      {blocksOpen && (
        <div className="cn-bubble-popover" onMouseDown={e => e.preventDefault()}>
          <span style={{ fontSize: 12 }}>整块操作</span>
          {([["up", "上移"], ["down", "下移"], ["duplicate", "复制"], ["delete", "删除"]] as const)
            .map(([action, text]) => (
              <button key={action} type="button" className="cn-code-action-btn" onClick={() => {
                const { first, last } = selectedBlocks(editor);
                if (action === "delete" && !window.confirm(`删除选中的 ${last - first + 1} 个顶层块及全部子内容？`)) return;
                runEditorAction(editor, action);
                setBlocksOpen(false);
              }}>{text}</button>
            ))}
        </div>
      )}
      {linkOpen && (
        <div className="cn-bubble-popover" onMouseDown={(e) => e.stopPropagation()}>
          <input
            type="url"
            className="cn-bubble-link-input"
            value={linkUrl}
            autoFocus
            placeholder="输入 https://..."
            onChange={(e) => setLinkUrl(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                applyLink();
              } else if (e.key === "Escape") {
                setLinkOpen(false);
              }
            }}
          />
          <button type="button" className="cn-code-action-btn" onClick={applyLink}>
            确定
          </button>
        </div>
      )}

      {colorOpen && (
        <div className="cn-bubble-popover" onMouseDown={(e) => e.stopPropagation()}>
          <HighlightColorPicker
            mode="both"
            onSelectTextColor={(key) => {
              if (key === "default") {
                editor.chain().focus().unsetColor().run();
              } else {
                const c = getTextColorVar(key);
                if (c) editor.chain().focus().setColor(c).run();
              }
              setColorOpen(false);
            }}
            onSelectBgColor={(key) => {
              if (key === "default") {
                editor.chain().focus().unsetHighlight().run();
              } else {
                const bg = getHighlightBgVar(key);
                if (bg) editor.chain().focus().setHighlight({ color: bg }).run();
              }
              setColorOpen(false);
            }}
          />
        </div>
      )}
      </div>
    </BubbleMenu>
  );
}
