import React, { useState } from "react";
import {
  Node,
  NodeViewContent,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  mergeAttributes,
  type NodeViewProps,
} from "@tiptap/react";
import { WOLAI_HIGHLIGHT_COLORS, getHighlightBgVar } from "@cloudnotes/ui";

const CALLOUT_ICONS = ["💡", "📌", "⚠️", "✅", "🔥", "📝", "🔒", "🚀", "💬", "🎯", "❗", "⭐"];

function CalloutBlockView({ node, updateAttributes, editor }: NodeViewProps) {
  const [pickerOpen, setPickerOpen] = useState(false);
  const icon = String(node.attrs.icon ?? "💡");
  const bgColor = String(node.attrs.bgColor ?? "blue");
  const bgVar = getHighlightBgVar(bgColor) ?? "var(--cn-hl-blue)";

  return (
    <NodeViewWrapper
      className="cn-callout"
      data-block-id={node.attrs.blockId}
      style={{ backgroundColor: bgVar }}
    >
      <div className="cn-callout-icon-wrap" contentEditable={false}>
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
          <div className="cn-callout-picker" onMouseDown={(e) => e.stopPropagation()}>
            <div className="cn-callout-picker-label">图标</div>
            <div className="cn-callout-emoji-grid">
              {CALLOUT_ICONS.map((em) => (
                <button
                  key={em}
                  type="button"
                  className="cn-callout-emoji-btn"
                  onClick={() => {
                    updateAttributes({ icon: em });
                    setPickerOpen(false);
                  }}
                >
                  {em}
                </button>
              ))}
            </div>
            <div className="cn-callout-picker-label" style={{ marginTop: 8 }}>
              Wolai 高亮底色
            </div>
            <div className="cn-callout-color-grid">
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
