import React, { useEffect, useRef, useState } from "react";
import {
  Node,
  NodeViewContent,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  mergeAttributes,
  type NodeViewProps,
} from "@tiptap/react";
import { EmojiPicker, WOLAI_HIGHLIGHT_COLORS, getHighlightBgVar } from "@cloudnotes/ui";

function CalloutBlockView({ node, updateAttributes, editor }: NodeViewProps) {
  const [pickerOpen, setPickerOpen] = useState(false);
  const pickerWrapRef = useRef<HTMLDivElement>(null);
  const icon = String(node.attrs.icon ?? "💡");
  const bgColor = String(node.attrs.bgColor ?? "blue");
  const bgVar = getHighlightBgVar(bgColor) ?? "var(--cn-hl-blue)";

  useEffect(() => {
    if (!pickerOpen) return;
    const handleOutside = (e: MouseEvent) => {
      if (pickerWrapRef.current && !pickerWrapRef.current.contains(e.target as globalThis.Node)) {
        setPickerOpen(false);
      }
    };
    const handleKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setPickerOpen(false);
    };
    document.addEventListener("mousedown", handleOutside, true);
    document.addEventListener("keydown", handleKey);
    return () => {
      document.removeEventListener("mousedown", handleOutside, true);
      document.removeEventListener("keydown", handleKey);
    };
  }, [pickerOpen]);

  return (
    <NodeViewWrapper
      className="cn-callout"
      data-block-id={node.attrs.blockId}
      style={{ backgroundColor: bgVar }}
    >
      <div ref={pickerWrapRef} className="cn-callout-icon-wrap" contentEditable={false}>
        <button
          type="button"
          className="cn-callout-icon-btn"
          title="更换图标与底色"
          disabled={!editor.isEditable}
          onClick={() => setPickerOpen((v) => !v)}
        >
          {icon}
        </button>

        {pickerOpen && editor.isEditable && (
          <div
            className="cn-callout-picker"
            style={{ width: 328, padding: 8 }}
            onMouseDown={(e) => e.stopPropagation()}
          >
            <div className="cn-callout-picker-label">高亮底色</div>
            <div className="cn-callout-color-grid" style={{ marginBottom: 8 }}>
              {WOLAI_HIGHLIGHT_COLORS.filter((c) => c.key !== "default").map((c) => (
                <button
                  key={c.key}
                  type="button"
                  title={c.label}
                  className={`cn-callout-color-dot ${bgColor === c.key ? "cn-callout-color-dot--active" : ""}`}
                  style={{ backgroundColor: c.bgVar }}
                  onClick={() => {
                    updateAttributes({ bgColor: c.key });
                    setPickerOpen(false);
                  }}
                />
              ))}
            </div>
            <EmojiPicker
              onSelect={(em) => {
                updateAttributes({ icon: em });
                setPickerOpen(false);
              }}
            />
          </div>
        )}
      </div>

      <NodeViewContent className="cn-callout-content" />
    </NodeViewWrapper>
  );
}

export const CalloutBlock = Node.create({
  name: "callout",
  group: "block",
  content: "block+",
  defining: true,

  addAttributes() {
    return {
      // Keep recovery metadata in the encrypted document only. Do not
      // export a hidden copy of note content to HTML or the clipboard.
      conflict: { default: null, rendered: false },
      icon: {
        default: "💡",
        parseHTML: (el) => el.getAttribute("data-icon") || "💡",
        renderHTML: (attrs) => ({ "data-icon": attrs.icon }),
      },
      bgColor: {
        default: "blue",
        parseHTML: (el) => el.getAttribute("data-bg-color") || "blue",
        renderHTML: (attrs) => ({ "data-bg-color": attrs.bgColor }),
      },
      borderColor: {
        default: null,
        parseHTML: (el) => el.getAttribute("data-border-color") || null,
        renderHTML: (attrs) => (attrs.borderColor ? { "data-border-color": attrs.borderColor } : {}),
      },
    };
  },

  parseHTML() {
    return [{ tag: 'div[data-type="callout"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "callout" }), 0];
  },

  addNodeView() {
    return ReactNodeViewRenderer(CalloutBlockView);
  },
});
