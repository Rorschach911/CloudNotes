import React, { useMemo, useState } from "react";
import {
  InputRule,
  Node,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  mergeAttributes,
  type NodeViewProps,
} from "@tiptap/react";
import katex from "katex";

function renderKatexSafe(latex: string, displayMode: boolean): { html: string; error: string | null } {
  if (!latex.trim()) {
    return { html: "", error: null };
  }
  try {
    const html = katex.renderToString(latex, {
      displayMode,
      throwOnError: false,
      strict: "ignore",
    });
    return { html, error: null };
  } catch (err) {
    return { html: "", error: err instanceof Error ? err.message : "公式解析错误" };
  }
}

function MathBlockView({ node, updateAttributes, editor, selected }: NodeViewProps) {
  const latex = String(node.attrs.latex ?? "");
  const [editing, setEditing] = useState(!latex.trim());
  const rendered = useMemo(() => renderKatexSafe(latex, true), [latex]);

  return (
    <NodeViewWrapper
      className={`cn-math-block ${selected ? "cn-block-selected" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      {editing && editor.isEditable ? (
        <div className="cn-math-editor" contentEditable={false}>
          <textarea
            className="cn-math-textarea"
            value={latex}
            rows={3}
            placeholder="输入 LaTeX 公式，例如：E = mc^2 或 \sum_{i=1}^{n} i"
            onChange={(e) => updateAttributes({ latex: e.target.value })}
            onKeyDown={(e) => {
              if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                e.preventDefault();
                setEditing(false);
              }
            }}
            autoFocus
          />
          <div className="cn-math-editor-bar">
            <span className="cn-math-hint">Ctrl+Enter 完成</span>
            <button
              type="button"
              className="cn-code-action-btn"
              onClick={() => setEditing(false)}
            >
              完成
            </button>
          </div>
          {rendered.html && (
            <div
              className="cn-math-preview-live"
              dangerouslySetInnerHTML={{ __html: rendered.html }}
            />
          )}
        </div>
      ) : (
        <div
          className="cn-math-display"
          contentEditable={false}
          onClick={() => {
            if (editor.isEditable) setEditing(true);
          }}
        >
          {rendered.error ? (
            <span className="cn-math-error">{rendered.error}</span>
          ) : rendered.html ? (
            <div dangerouslySetInnerHTML={{ __html: rendered.html }} />
          ) : (
            <span className="cn-math-placeholder">点击输入 LaTeX 数学公式 ($$...$$)</span>
          )}
        </div>
      )}
    </NodeViewWrapper>
  );
}

export const MathBlock = Node.create({
  name: "mathBlock",
  group: "block",
  atom: true,
  selectable: true,

  addAttributes() {
    return {
      latex: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-latex") || "",
        renderHTML: (attrs) => ({ "data-latex": attrs.latex }),
      },
    };
  },

  parseHTML() {
    return [{ tag: 'div[data-type="math-block"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "math-block" })];
  },

  addInputRules() {
    return [
      new InputRule({
        find: /^\$\$([^$]+)\$\$$/,
        handler: ({ state, range, match }) => {
          const latex = (match[1] ?? "").trim();
          const node = this.type.create({ latex });
          state.tr.replaceRangeWith(range.from, range.to, node);
        },
      }),
    ];
  },

  addNodeView() {
    return ReactNodeViewRenderer(MathBlockView);
  },
});

function InlineMathView({ node, updateAttributes, editor }: NodeViewProps) {
  const latex = String(node.attrs.latex ?? "");
  const [editing, setEditing] = useState(false);
  const rendered = useMemo(() => renderKatexSafe(latex, false), [latex]);

  if (editing && editor.isEditable) {
    return (
      <NodeViewWrapper as="span" className="cn-inline-math-edit" contentEditable={false}>
        <input
          type="text"
          className="cn-inline-math-input"
          value={latex}
          autoFocus
          placeholder="LaTeX..."
          onChange={(e) => updateAttributes({ latex: e.target.value })}
          onBlur={() => setEditing(false)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === "Escape") {
              e.preventDefault();
              setEditing(false);
            }
          }}
        />
      </NodeViewWrapper>
    );
  }

  return (
    <NodeViewWrapper
      as="span"
      className="cn-inline-math"
      contentEditable={false}
      title={latex ? `公式: ${latex}（点击编辑）` : "点击输入行内公式"}
      onClick={() => {
        if (editor.isEditable) setEditing(true);
      }}
    >
      {rendered.html ? (
        <span dangerouslySetInnerHTML={{ __html: rendered.html }} />
      ) : (
        <span className="cn-math-placeholder">$...$</span>
      )}
    </NodeViewWrapper>
  );
}

export const InlineMath = Node.create({
  name: "inlineMath",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,

  addAttributes() {
    return {
      latex: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-latex") || "",
        renderHTML: (attrs) => ({ "data-latex": attrs.latex }),
      },
    };
  },

  parseHTML() {
    return [{ tag: 'span[data-type="inline-math"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["span", mergeAttributes(HTMLAttributes, { "data-type": "inline-math" })];
  },

  addInputRules() {
    return [
      new InputRule({
        find: /(?<!\$)\$([^$\n]+)\$(?!\$)/,
        handler: ({ state, range, match }) => {
          const latex = (match[1] ?? "").trim();
          if (!latex) return;
          const node = this.type.create({ latex });
          state.tr.replaceRangeWith(range.from, range.to, node);
        },
      }),
    ];
  },

  addNodeView() {
    return ReactNodeViewRenderer(InlineMathView);
  },
});
