import React, { useRef } from "react";
import {
  Node,
  NodeViewContent,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  mergeAttributes,
  type NodeViewProps,
} from "@tiptap/react";
import { Plus, Trash2 } from "lucide-react";
import { ulid } from "ulid";
import { useEditorRuntime } from "../context/EditorContext";

const MIN_RATIO = 0.12;
const MAX_COLUMNS = 5;

function ColumnListView({ node, editor, getPos }: NodeViewProps) {
  const { isMobile } = useEditorRuntime();
  const containerRef = useRef<HTMLDivElement>(null);
  const colCount = node.childCount;

  const addColumn = () => {
    if (!editor.isEditable || colCount >= MAX_COLUMNS || typeof getPos !== "function") return;
    const pos = getPos();
    if (typeof pos !== "number") return;

    const newCount = colCount + 1;
    const equalRatio = Number((1 / newCount).toFixed(4));

    const tr = editor.state.tr;
    let childOffset = pos + 1;
    for (let i = 0; i < node.childCount; i++) {
      const col = node.child(i);
      tr.setNodeMarkup(childOffset, undefined, { ...col.attrs, widthRatio: equalRatio });
      childOffset += col.nodeSize;
    }

    const colType = editor.schema.nodes.column;
    const paraType = editor.schema.nodes.paragraph;
    if (colType && paraType) {
      const newCol = colType.create(
        { blockId: ulid(), widthRatio: equalRatio },
        paraType.create({ blockId: ulid() }),
      );
      tr.insert(pos + node.nodeSize - 1, newCol);
      editor.view.dispatch(tr);
    }
  };

  const removeLastColumn = () => {
    if (!editor.isEditable || colCount <= 2 || typeof getPos !== "function") return;
    const pos = getPos();
    if (typeof pos !== "number") return;

    const lastCol = node.child(colCount - 1);
    const lastColPos = pos + node.nodeSize - 1 - lastCol.nodeSize;
    const newCount = colCount - 1;
    const equalRatio = Number((1 / newCount).toFixed(4));

    const tr = editor.state.tr;
    tr.delete(lastColPos, lastColPos + lastCol.nodeSize);

    let childOffset = pos + 1;
    for (let i = 0; i < newCount; i++) {
      const col = tr.doc.nodeAt(childOffset);
      if (col) {
        tr.setNodeMarkup(childOffset, undefined, { ...col.attrs, widthRatio: equalRatio });
        childOffset += col.nodeSize;
      }
    }
    editor.view.dispatch(tr);
  };

  const startResize = (dividerIndex: number, e: React.MouseEvent) => {
    if (!editor.isEditable || isMobile || typeof getPos !== "function") return;
    e.preventDefault();
    e.stopPropagation();

    const containerEl = containerRef.current;
    if (!containerEl) return;
    const totalWidth = containerEl.getBoundingClientRect().width;
    if (totalWidth <= 0) return;

    const startX = e.clientX;
    const leftNode = node.child(dividerIndex);
    const rightNode = node.child(dividerIndex + 1);
    if (!leftNode || !rightNode) return;

    const startLeft = Number(leftNode.attrs.widthRatio || 1 / colCount);
    const startRight = Number(rightNode.attrs.widthRatio || 1 / colCount);
    const combined = startLeft + startRight;

    const onMove = (ev: MouseEvent) => {
      const deltaRatio = (ev.clientX - startX) / totalWidth;
      const nextLeft = Math.max(MIN_RATIO, Math.min(combined - MIN_RATIO, startLeft + deltaRatio));
      const nextRight = Number((combined - nextLeft).toFixed(4));
      const roundedLeft = Number(nextLeft.toFixed(4));

      const pos = getPos();
      if (typeof pos !== "number") return;
      const latestList = editor.state.doc.nodeAt(pos);
      if (!latestList) return;

      let offset = pos + 1;
      let leftPos = -1;
      let rightPos = -1;
      for (let i = 0; i < latestList.childCount; i++) {
        if (i === dividerIndex) leftPos = offset;
        if (i === dividerIndex + 1) rightPos = offset;
        offset += latestList.child(i).nodeSize;
      }
      if (leftPos < 0 || rightPos < 0) return;

      const lNode = editor.state.doc.nodeAt(leftPos);
      const rNode = editor.state.doc.nodeAt(rightPos);
      if (!lNode || !rNode) return;

      const tr = editor.state.tr
        .setNodeMarkup(leftPos, undefined, { ...lNode.attrs, widthRatio: roundedLeft })
        .setNodeMarkup(rightPos, undefined, { ...rNode.attrs, widthRatio: nextRight });
      editor.view.dispatch(tr);
    };

    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };

    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  // Compute cumulative divider positions (%) for desktop resize handles
  const dividerPercents: number[] = [];
  if (!isMobile && colCount >= 2) {
    let sum = 0;
    const ratios: number[] = [];
    for (let i = 0; i < colCount; i++) {
      ratios.push(Number(node.child(i).attrs.widthRatio || 1 / colCount));
    }
    const total = ratios.reduce((a, b) => a + b, 0) || 1;
    for (let i = 0; i < colCount - 1; i++) {
      sum += (ratios[i] / total) * 100;
      dividerPercents.push(sum);
    }
  }

  return (
    <NodeViewWrapper
      className={`cn-column-list-wrap ${isMobile ? "cn-column-list-wrap--mobile" : ""}`}
      data-block-id={node.attrs.blockId}
      data-mobile={isMobile ? "true" : "false"}
    >
      {editor.isEditable && (
        <div className="cn-column-list-controls" contentEditable={false}>
          <span className="cn-column-list-badge">{colCount} 栏布局</span>
          {colCount < MAX_COLUMNS && (
            <button
              type="button"
              className="cn-code-action-btn"
              title="增加一栏（最多 5 栏）"
              onClick={addColumn}
            >
              <Plus size={12} /> 加栏
            </button>
          )}
          {colCount > 2 && (
            <button
              type="button"
              className="cn-code-action-btn"
              title="移除最后一栏"
              onClick={removeLastColumn}
            >
              <Trash2 size={12} /> 减栏
            </button>
          )}
        </div>
      )}

      <div ref={containerRef} className="cn-column-list-inner">
        <NodeViewContent className="cn-column-list-grid" />
        {!isMobile &&
          editor.isEditable &&
          dividerPercents.map((pct, idx) => (
            <div
              key={idx}
              contentEditable={false}
              className="cn-column-resizer"
              style={{ left: `${pct}%` }}
              title="拖拽调整列宽比例"
              onMouseDown={(e) => startResize(idx, e)}
            />
          ))}
      </div>
    </NodeViewWrapper>
  );
}

function ColumnView({ node }: NodeViewProps) {
  const { isMobile } = useEditorRuntime();
  const ratio = typeof node.attrs.widthRatio === "number" && node.attrs.widthRatio > 0 ? node.attrs.widthRatio : 0.5;

  return (
    <NodeViewWrapper
      className="cn-column-item"
      data-block-id={node.attrs.blockId}
      data-width-ratio={ratio}
      style={isMobile ? undefined : { flex: `${ratio} 1 0%` }}
    >
      <NodeViewContent className="cn-column-content" />
    </NodeViewWrapper>
  );
}

export const ColumnList = Node.create({
  name: "columnList",
  group: "block",
  content: "column{2,5}",
  defining: true,

  parseHTML() {
    return [{ tag: 'div[data-type="column-list"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "column-list" }), 0];
  },

  addNodeView() {
    return ReactNodeViewRenderer(ColumnListView);
  },
});

export const Column = Node.create({
  name: "column",
  content: "block+",
  defining: true,
  isolating: true,

  addAttributes() {
    return {
      widthRatio: {
        default: 0.5,
        parseHTML: (el) => {
          const v = parseFloat(el.getAttribute("data-width-ratio") || "0.5");
          return Number.isFinite(v) && v > 0 ? v : 0.5;
        },
        renderHTML: (attrs) => ({ "data-width-ratio": String(attrs.widthRatio ?? 0.5) }),
      },
    };
  },

  parseHTML() {
    return [{ tag: 'div[data-type="column"]' }];
  },

  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-type": "column" }), 0];
  },

  addNodeView() {
    return ReactNodeViewRenderer(ColumnView);
  },
});
