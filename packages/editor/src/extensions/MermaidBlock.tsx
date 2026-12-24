import React, { useEffect, useId, useState } from "react";
import {
  Node,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  mergeAttributes,
  type NodeViewProps,
} from "@tiptap/react";
import mermaid from "mermaid";
import { Code2, Columns2, Eye } from "lucide-react";

let mermaidInitialized = false;

function ensureMermaidInit() {
  if (mermaidInitialized) return;
  mermaidInitialized = true;
  try {
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      theme: "neutral",
    });
  } catch {
    // Ignore init errors in headless environments
  }
}

function MermaidBlockView({ node, updateAttributes, editor, selected }: NodeViewProps) {
  const code = String(node.attrs.code ?? "graph TD\n  A[开始] --> B[完成]");
  const viewMode = (node.attrs.viewMode as "preview" | "split" | "code") || "preview";
  const [svg, setSvg] = useState<string>("");
  const [error, setError] = useState<string | null>(null);
  const reactId = useId().replace(/[^a-zA-Z0-9]/g, "");

  useEffect(() => {
    let cancelled = false;
    if (viewMode === "code") return;

    ensureMermaidInit();
    const renderDiagram = async () => {
      try {
        const result = await mermaid.render(`cn-mmd-${reactId}-${Date.now()}`, code);
        if (!cancelled) {
          setSvg(result.svg);
          setError(null);
        }
      } catch (err) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : "Mermaid 语法解析失败");
        }
      }
    };

    const timer = setTimeout(() => {
      void renderDiagram();
    }, 150);

    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [code, viewMode, reactId]);

  return (
    <NodeViewWrapper
      className={`cn-mermaid-block ${selected ? "cn-block-selected" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      <div className="cn-mermaid-toolbar" contentEditable={false}>
        <span className="cn-mermaid-badge">Mermaid 图表</span>
        <div className="cn-mermaid-modes">
          <button
            type="button"
            className={`cn-code-action-btn ${viewMode === "preview" ? "cn-code-action-btn--active" : ""}`}
            onClick={() => updateAttributes({ viewMode: "preview" })}
          >
            <Eye size={13} /> 预览
          </button>
          <button
            type="button"
            className={`cn-code-action-btn ${viewMode === "split" ? "cn-code-action-btn--active" : ""}`}
            onClick={() => updateAttributes({ viewMode: "split" })}
          >
            <Columns2 size={13} /> 分栏
          </button>
          <button
            type="button"
            className={`cn-code-action-btn ${viewMode === "code" ? "cn-code-action-btn--active" : ""}`}
            onClick={() => updateAttributes({ viewMode: "code" })}
          >
            <Code2 size={13} /> 源码
          </button>
        </div>
      </div>

      <div className={`cn-mermaid-body cn-mermaid-body--${viewMode}`} contentEditable={false}>
        {(viewMode === "code" || viewMode === "split") && (
          <textarea
            className="cn-mermaid-textarea"
            value={code}
            readOnly={!editor.isEditable}
            rows={6}
            placeholder="输入 Mermaid 图表源码..."
            onChange={(e) => updateAttributes({ code: e.target.value })}
          />
        )}
        {(viewMode === "preview" || viewMode === "split") && (
          <div className="cn-mermaid-preview">
            {error ? (
              <div className="cn-math-error">{error}</div>
            ) : svg ? (
              <div dangerouslySetInnerHTML={{ __html: svg }} />
            ) : (
              <span className="cn-math-placeholder">正在渲染 Mermaid 图表...</span>
            )}
          </div>
        )}
      </div>
    </NodeViewWrapper>
  );
}

export const MermaidBlock = Node.create({
  name: "mermaidBlock",
  group: "block",
  atom: true,
  selectable: true,

  addAttributes() {
    return {
      code: {
        default: "graph TD\n  A[开始] --> B[完成]",
        parseHTML: (el) => el.getAttribute("data-code") || "",
        renderHTML: (attrs) => ({ "data-code": attrs.code }),
      },
      viewMode: {
        default: "preview",
        parseHTML: (el) => el.getAttribute("data-view-mode") || "preview",
        renderHTML: (attrs) => ({ "data-view-mode": attrs.viewMode }),
      },
    };
  },

  parseHTML() {
    return [{ tag: 'div[data-type="mermaid-block"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "mermaid-block" })];
  },

  addNodeView() {
    return ReactNodeViewRenderer(MermaidBlockView);
  },
});
