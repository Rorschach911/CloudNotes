import React, { useState } from "react";
import type { BlockPreview } from "@cloudnotes/shared-types";
import {
  Node,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  mergeAttributes,
  type NodeViewProps,
} from "@tiptap/react";
import { CornerDownRight } from "lucide-react";
import { useEditorRuntime } from "../context/EditorContext";

// ---------------------------------------------------------------------------
// Inline Page Link (`[[`)
// ---------------------------------------------------------------------------

function PageLinkView({ node }: NodeViewProps) {
  const { pages, onNavigatePage } = useEditorRuntime();
  const targetPageId = String(node.attrs.targetPageId ?? "");
  const fallbackLabel = String(node.attrs.label ?? "");

  const targetPage = pages.find((p) => p.id === targetPageId);
  const isDeleted = targetPage ? targetPage.is_deleted : pages.length > 0;
  const displayTitle = targetPage?.title || fallbackLabel || "未找到页面";
  const displayIcon = targetPage?.icon || "📄";

  return (
    <NodeViewWrapper
      as="span"
      className={`cn-page-link ${isDeleted ? "cn-page-link--deleted" : ""}`}
      contentEditable={false}
      onClick={(e: React.MouseEvent) => {
        e.preventDefault();
        e.stopPropagation();
        if (!isDeleted && targetPageId) {
          onNavigatePage?.(targetPageId);
        }
      }}
      title={isDeleted ? "目标页面已移入回收站或不存在" : `跳转到页面：${displayTitle}`}
    >
      <span className="cn-page-link-icon">{displayIcon}</span>
      <span className="cn-page-link-label">{displayTitle}</span>
    </NodeViewWrapper>
  );
}

export const PageLinkNode = Node.create({
  name: "pageLink",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,

  addAttributes() {
    return {
      targetPageId: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-target-page-id") || "",
        renderHTML: (attrs) => ({ "data-target-page-id": attrs.targetPageId }),
      },
      label: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-label") || "",
        renderHTML: (attrs) => (attrs.label ? { "data-label": attrs.label } : {}),
      },
    };
  },

  parseHTML() {
    return [{ tag: 'span[data-type="page-link"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["span", mergeAttributes(HTMLAttributes, { "data-type": "page-link" })];
  },

  addNodeView() {
    return ReactNodeViewRenderer(PageLinkView);
  },
});

// ---------------------------------------------------------------------------
// Inline Block Ref (`((`) with Hover Preview Popover
// ---------------------------------------------------------------------------

function BlockRefView({ node }: NodeViewProps) {
  const { onNavigatePage, onFetchBlockPreview } = useEditorRuntime();
  const targetPageId = String(node.attrs.targetPageId ?? "");
  const targetBlockId = String(node.attrs.targetBlockId ?? "");
  const fallbackLabel = String(node.attrs.label ?? "");

  const [hovered, setHovered] = useState(false);
  const [loading, setLoading] = useState(false);
  const [preview, setPreview] = useState<BlockPreview | null>(null);

  const handleMouseEnter = async () => {
    setHovered(true);
    if (!preview && onFetchBlockPreview && targetPageId && targetBlockId) {
      setLoading(true);
      try {
        const res = await onFetchBlockPreview(targetPageId, targetBlockId);
        setPreview(res);
      } finally {
        setLoading(false);
      }
    }
  };

  return (
    <NodeViewWrapper
      as="span"
      className="cn-block-ref-wrap"
      contentEditable={false}
      onMouseEnter={() => void handleMouseEnter()}
      onMouseLeave={() => setHovered(false)}
    >
      <span
        className="cn-block-ref"
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (targetPageId && targetBlockId) {
            onNavigatePage?.(targetPageId, targetBlockId);
          }
        }}
      >
        <CornerDownRight size={12} />
        <span>{preview?.plain_text?.slice(0, 28) || fallbackLabel || `块引用 ${targetBlockId.slice(0, 6)}`}</span>
      </span>

      {hovered && (
        <div className="cn-block-ref-popover" role="tooltip">
          {loading ? (
            <div className="cn-block-ref-popover-meta">加载块预览中...</div>
          ) : preview ? (
            <>
              <div className="cn-block-ref-popover-header">
                <span>{preview.page_icon || "📄"}</span>
                <span>{preview.page_title}</span>
              </div>
              <div className="cn-block-ref-popover-body">
                {preview.plain_text || "(空块)"}
              </div>
            </>
          ) : (
            <div className="cn-block-ref-popover-meta">
              {fallbackLabel || `目标块：${targetBlockId}`}
            </div>
          )}
        </div>
      )}
    </NodeViewWrapper>
  );
}

export const BlockRefNode = Node.create({
  name: "blockRef",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,

  addAttributes() {
    return {
      targetPageId: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-target-page-id") || "",
        renderHTML: (attrs) => ({ "data-target-page-id": attrs.targetPageId }),
      },
      targetBlockId: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-target-block-id") || "",
        renderHTML: (attrs) => ({ "data-target-block-id": attrs.targetBlockId }),
      },
      label: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-label") || "",
        renderHTML: (attrs) => (attrs.label ? { "data-label": attrs.label } : {}),
      },
    };
  },

  parseHTML() {
    return [{ tag: 'span[data-type="block-ref"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["span", mergeAttributes(HTMLAttributes, { "data-type": "block-ref" })];
  },

  addNodeView() {
    return ReactNodeViewRenderer(BlockRefView);
  },
});
