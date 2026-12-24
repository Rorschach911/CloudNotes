import React from "react";
import {
  Node,
  NodeViewContent,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  mergeAttributes,
  type NodeViewProps,
} from "@tiptap/react";
import { ChevronRight } from "lucide-react";

function ToggleBlockView({ node, updateAttributes, editor }: NodeViewProps) {
  const collapsed = Boolean(node.attrs.collapsed);
  const summary = String(node.attrs.summary ?? "");

  return (
    <NodeViewWrapper
      className={`cn-toggle-block ${collapsed ? "cn-toggle-block--collapsed" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      <div className="cn-toggle-header" contentEditable={false}>
        <button
          type="button"
          className="cn-toggle-chevron"
          aria-expanded={!collapsed}
          aria-label={collapsed ? "展开折叠块" : "收起折叠块"}
          onClick={() => updateAttributes({ collapsed: !collapsed })}
        >
          <ChevronRight
            size={16}
            style={{
              transform: collapsed ? "rotate(0deg)" : "rotate(90deg)",
              transition: "transform 140ms ease",
            }}
          />
        </button>
        <input
          type="text"
          className="cn-toggle-summary-input"
          value={summary}
          readOnly={!editor.isEditable}
          placeholder="折叠标题..."
          onChange={(e) => updateAttributes({ summary: e.target.value })}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              if (collapsed) updateAttributes({ collapsed: false });
            }
          }}
        />
      </div>
      <div className="cn-toggle-body" style={{ display: collapsed ? "none" : "block" }}>
        <NodeViewContent className="cn-toggle-content" />
      </div>
    </NodeViewWrapper>
  );
}

export const ToggleBlock = Node.create({
  name: "toggleBlock",
  group: "block",
  content: "block+",
  defining: true,

  addAttributes() {
    return {
      summary: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-summary") || "",
        renderHTML: (attrs) => ({ "data-summary": attrs.summary }),
      },
      collapsed: {
        default: false,
        parseHTML: (el) => el.getAttribute("data-collapsed") === "true",
        renderHTML: (attrs) => ({ "data-collapsed": String(Boolean(attrs.collapsed)) }),
      },
    };
  },

  parseHTML() {
    return [{ tag: 'div[data-type="toggle-block"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "toggle-block" }), 0];
  },

  addNodeView() {
    return ReactNodeViewRenderer(ToggleBlockView);
  },
});
