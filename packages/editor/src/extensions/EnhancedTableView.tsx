import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  NodeViewContent,
  NodeViewWrapper,
  type NodeViewProps,
} from "@tiptap/react";
import type { BlockColorKey } from "@cloudnotes/shared-types";
import { HighlightColorPicker } from "@cloudnotes/ui";
import {
  AlignCenter,
  AlignLeft,
  AlignRight,
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  GripHorizontal,
  GripVertical,
  Palette,
  Plus,
  Trash2,
} from "lucide-react";
import { useEditorRuntime } from "../context/EditorContext";

const DEFAULT_COL_WIDTH = 160;
const MIN_COL_WIDTH = 72;
const MAX_COL_WIDTH = 640;

function getTableDimensions(node: NodeViewProps["node"]): {
  rowCount: number;
  colCount: number;
  colWidths: number[];
} {
  const rowCount = node.childCount;
  const colCount = rowCount > 0 ? node.child(0).childCount : 0;
  const rawWidths = Array.isArray(node.attrs.colWidths) ? (node.attrs.colWidths as number[]) : [];
  const colWidths = Array.from({ length: colCount }, (_, i) =>
    typeof rawWidths[i] === "number" && rawWidths[i] >= MIN_COL_WIDTH
      ? rawWidths[i]
      : DEFAULT_COL_WIDTH,
  );
  return { rowCount, colCount, colWidths };
}

export function EnhancedTableView({ node, editor, getPos, updateAttributes }: NodeViewProps) {
  const { isMobile } = useEditorRuntime();
  const scrollRef = useRef<HTMLDivElement>(null);
  const [scrollShadows, setScrollShadows] = useState({ left: false, right: false });
  const [hovered, setHovered] = useState(false);
  const [colorPickerOpen, setColorPickerOpen] = useState(false);
  const [activeCoords, setActiveCoords] = useState<{ row: number; col: number } | null>(null);
  const [dragState, setDragState] = useState<{ kind: "row" | "col"; from: number } | null>(null);

  const hasHeaderRow = Boolean(node.attrs.hasHeaderRow);
  const hasHeaderCol = Boolean(node.attrs.hasHeaderCol);
  const { rowCount, colCount, colWidths } = getTableDimensions(node);

  const updateScrollShadows = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    setScrollShadows({
      left: el.scrollLeft > 4,
      right: el.scrollLeft + el.clientWidth < el.scrollWidth - 4,
    });
  }, []);

  useEffect(() => {
    updateScrollShadows();
    window.addEventListener("resize", updateScrollShadows);
    return () => window.removeEventListener("resize", updateScrollShadows);
  }, [updateScrollShadows, colCount, colWidths]);

  // Track whether cursor selection is currently inside this table (and which row/col)
  useEffect(() => {
    const syncActiveCell = () => {
      if (typeof getPos !== "function") return;
      const tablePos = getPos();
      if (typeof tablePos !== "number") return;
      const tableEnd = tablePos + node.nodeSize;
      const { from } = editor.state.selection;
      if (from < tablePos || from > tableEnd) {
        setActiveCoords(null);
        return;
      }

      let offset = tablePos + 1;
      for (let r = 0; r < node.childCount; r++) {
        const rowNode = node.child(r);
        const rowEnd = offset + rowNode.nodeSize;
        if (from >= offset && from <= rowEnd) {
          let cellOffset = offset + 1;
          for (let c = 0; c < rowNode.childCount; c++) {
            const cellNode = rowNode.child(c);
            const cellEnd = cellOffset + cellNode.nodeSize;
            if (from >= cellOffset && from <= cellEnd) {
              setActiveCoords({ row: r, col: c });
              return;
            }
            cellOffset = cellEnd;
          }
        }
        offset = rowEnd;
      }
      setActiveCoords({ row: 0, col: 0 });
    };

    syncActiveCell();
    editor.on("selectionUpdate", syncActiveCell);
    editor.on("update", syncActiveCell);
    return () => {
      editor.off("selectionUpdate", syncActiveCell);
      editor.off("update", syncActiveCell);
    };
  }, [editor, getPos, node]);

  /**
   * Rebuilds the table node from transformed row arrays & metadata cleanly in one atomic transaction.
   */
  const replaceTableStructure = useCallback(
    (
      nextRows: Array<Array<import("@tiptap/pm/model").Node>>,
      nextOpts?: {
        hasHeaderRow?: boolean;
        hasHeaderCol?: boolean;
        colWidths?: number[];
      },
    ) => {
      if (!editor.isEditable || typeof getPos !== "function") return;
      const pos = getPos();
      if (typeof pos !== "number") return;
      const currentTable = editor.state.doc.nodeAt(pos);
      if (!currentTable) return;

      const schema = editor.schema;
      const tableType = schema.nodes.table;
      const rowType = schema.nodes.tableRow;
      const headerType = schema.nodes.tableHeader;
      const cellType = schema.nodes.tableCell;
      if (!tableType || !rowType || !headerType || !cellType) return;

      const nextHeaderRow = nextOpts?.hasHeaderRow ?? Boolean(currentTable.attrs.hasHeaderRow);
      const nextHeaderCol = nextOpts?.hasHeaderCol ?? Boolean(currentTable.attrs.hasHeaderCol);
      const nextColCount = nextRows[0]?.length ?? 1;
      const nextColWidths =
        nextOpts?.colWidths ??
        Array.from({ length: nextColCount }, (_, i) => colWidths[i] ?? DEFAULT_COL_WIDTH);

      const pmRows = nextRows.map((cells, rIdx) => {
        const pmCells = cells.map((cell, cIdx) => {
          const isHeader = (nextHeaderRow && rIdx === 0) || (nextHeaderCol && cIdx === 0);
          const targetType = isHeader ? headerType : cellType;
          return targetType.create(
            {
              ...cell.attrs,
              colwidth: [nextColWidths[cIdx] ?? DEFAULT_COL_WIDTH],
            },
            cell.content,
            cell.marks,
          );
        });
        return rowType.create(null, pmCells);
      });

      const nextTable = tableType.create(
        {
          ...currentTable.attrs,
          hasHeaderRow: nextHeaderRow,
          hasHeaderCol: nextHeaderCol,
          colWidths: nextColWidths,
        },
        pmRows,
      );

      const tr = editor.state.tr.replaceWith(pos, pos + currentTable.nodeSize, nextTable);
      editor.view.dispatch(tr);
    },
    [editor, getPos, colWidths],
  );

  const extractCellMatrix = useCallback(() => {
    const matrix: Array<Array<import("@tiptap/pm/model").Node>> = [];
    for (let r = 0; r < node.childCount; r++) {
      const row = node.child(r);
      const cells: Array<import("@tiptap/pm/model").Node> = [];
      for (let c = 0; c < row.childCount; c++) {
        cells.push(row.child(c));
      }
      matrix.push(cells);
    }
    return matrix;
  }, [node]);

  const makeEmptyCell = useCallback(() => {
    const cellType = editor.schema.nodes.tableCell;
    const paraType = editor.schema.nodes.paragraph;
    return cellType.create(
      { colspan: 1, rowspan: 1, colwidth: [DEFAULT_COL_WIDTH], align: "left", bgColor: null },
      paraType.create(),
    );
  }, [editor]);

  const insertRowAt = (index: number) => {
    const matrix = extractCellMatrix();
    const newRow = Array.from({ length: Math.max(1, colCount) }, () => makeEmptyCell());
    matrix.splice(index, 0, newRow);
    replaceTableStructure(matrix);
  };

  const deleteRowAt = (index: number) => {
    if (rowCount <= 1) return;
    const matrix = extractCellMatrix();
    matrix.splice(index, 1);
    replaceTableStructure(matrix);
  };

  const moveRow = (from: number, to: number) => {
    if (from === to || from < 0 || to < 0 || from >= rowCount || to >= rowCount) return;
    const matrix = extractCellMatrix();
    const [moved] = matrix.splice(from, 1);
    matrix.splice(to, 0, moved);
    replaceTableStructure(matrix);
  };

  const insertColAt = (index: number) => {
    const matrix = extractCellMatrix();
    const nextWidths = [...colWidths];
    nextWidths.splice(index, 0, DEFAULT_COL_WIDTH);
    for (const row of matrix) {
      row.splice(index, 0, makeEmptyCell());
    }
    replaceTableStructure(matrix, { colWidths: nextWidths });
  };

  const deleteColAt = (index: number) => {
    if (colCount <= 1) return;
    const matrix = extractCellMatrix();
    const nextWidths = [...colWidths];
    nextWidths.splice(index, 1);
    for (const row of matrix) {
      row.splice(index, 1);
    }
    replaceTableStructure(matrix, { colWidths: nextWidths });
  };

  const moveCol = (from: number, to: number) => {
    if (from === to || from < 0 || to < 0 || from >= colCount || to >= colCount) return;
    const matrix = extractCellMatrix();
    const nextWidths = [...colWidths];
    const [movedW] = nextWidths.splice(from, 1);
    nextWidths.splice(to, 0, movedW);
    for (const row of matrix) {
      const [movedCell] = row.splice(from, 1);
      row.splice(to, 0, movedCell);
    }
    replaceTableStructure(matrix, { colWidths: nextWidths });
  };

  const toggleHeaderRow = () => {
    const matrix = extractCellMatrix();
    replaceTableStructure(matrix, { hasHeaderRow: !hasHeaderRow });
  };

  const toggleHeaderCol = () => {
    const matrix = extractCellMatrix();
    replaceTableStructure(matrix, { hasHeaderCol: !hasHeaderCol });
  };

  const updateCellAttr = (
    targetRow: number,
    targetCol: number,
    patch: Record<string, unknown>,
    applyToColumn = false,
  ) => {
    if (!editor.isEditable || typeof getPos !== "function") return;
    const pos = getPos();
    if (typeof pos !== "number") return;
    const tr = editor.state.tr;
    let rowOffset = pos + 1;

    for (let r = 0; r < node.childCount; r++) {
      const rowNode = node.child(r);
      let cellOffset = rowOffset + 1;
      for (let c = 0; c < rowNode.childCount; c++) {
        const cellNode = rowNode.child(c);
        if ((applyToColumn && c === targetCol) || (r === targetRow && c === targetCol)) {
          tr.setNodeMarkup(cellOffset, undefined, { ...cellNode.attrs, ...patch });
        }
        cellOffset += cellNode.nodeSize;
      }
      rowOffset += rowNode.nodeSize;
    }

    editor.view.dispatch(tr);
  };

  const startColResize = (colIndex: number, e: React.MouseEvent) => {
    if (!editor.isEditable) return;
    e.preventDefault();
    e.stopPropagation();

    const startX = e.clientX;
    const startW = colWidths[colIndex] ?? DEFAULT_COL_WIDTH;
    const latestWidths = [...colWidths];

    const onMove = (ev: MouseEvent) => {
      const nextW = Math.max(MIN_COL_WIDTH, Math.min(MAX_COL_WIDTH, Math.round(startW + (ev.clientX - startX))));
      latestWidths[colIndex] = nextW;
      updateAttributes({ colWidths: [...latestWidths] });
    };

    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      // Persist colWidths into both table attrs and cells
      const matrix = extractCellMatrix();
      replaceTableStructure(matrix, { colWidths: latestWidths });
    };

    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const activeRow = activeCoords?.row ?? 0;
  const activeCol = activeCoords?.col ?? 0;
  const isFocused = activeCoords !== null;
  const showDesktopChrome = editor.isEditable && !isMobile && (hovered || isFocused);

  const activeCellNode =
    activeCoords &&
    activeCoords.row < node.childCount &&
    activeCoords.col < node.child(activeCoords.row).childCount
      ? node.child(activeCoords.row).child(activeCoords.col)
      : null;

  const activeAlign = (activeCellNode?.attrs?.align as "left" | "center" | "right") || "left";
  const activeBgColor = (activeCellNode?.attrs?.bgColor as BlockColorKey | null) ?? "default";

  return (
    <NodeViewWrapper
      className={`cn-enhanced-table-block ${isFocused ? "cn-enhanced-table-block--focused" : ""}`}
      data-block-id={node.attrs.blockId}
      data-has-header-row={String(hasHeaderRow)}
      data-has-header-col={String(hasHeaderCol)}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => {
        setHovered(false);
        setColorPickerOpen(false);
      }}
    >
      {/* Floating Table Controls Toolbar (Desktop focused/hovered OR Mobile focused tap bar) */}
      {editor.isEditable && (isFocused || (!isMobile && hovered)) && (
        <div
          className={`cn-table-toolbar ${isMobile ? "cn-table-toolbar--mobile" : ""}`}
          contentEditable={false}
          onMouseDown={(e) => e.preventDefault()}
        >
          <button
            type="button"
            className={`cn-table-tool-btn ${hasHeaderRow ? "cn-table-tool-btn--active" : ""}`}
            onClick={toggleHeaderRow}
            title="开启/关闭表头行"
          >
            表头行
          </button>
          <button
            type="button"
            className={`cn-table-tool-btn ${hasHeaderCol ? "cn-table-tool-btn--active" : ""}`}
            onClick={toggleHeaderCol}
            title="开启/关闭表头列"
          >
            表头列
          </button>

          <span className="cn-table-tool-sep" />

          <button
            type="button"
            className={`cn-table-tool-btn ${activeAlign === "left" ? "cn-table-tool-btn--active" : ""}`}
            onClick={() => updateCellAttr(activeRow, activeCol, { align: "left" })}
            title="左对齐"
          >
            <AlignLeft size={13} />
          </button>
          <button
            type="button"
            className={`cn-table-tool-btn ${activeAlign === "center" ? "cn-table-tool-btn--active" : ""}`}
            onClick={() => updateCellAttr(activeRow, activeCol, { align: "center" })}
            title="居中对齐"
          >
            <AlignCenter size={13} />
          </button>
          <button
            type="button"
            className={`cn-table-tool-btn ${activeAlign === "right" ? "cn-table-tool-btn--active" : ""}`}
            onClick={() => updateCellAttr(activeRow, activeCol, { align: "right" })}
            title="右对齐"
          >
            <AlignRight size={13} />
          </button>

          <div style={{ position: "relative", display: "inline-flex" }}>
            <button
              type="button"
              className={`cn-table-tool-btn ${activeBgColor && activeBgColor !== "default" ? "cn-table-tool-btn--active" : ""}`}
              onClick={() => setColorPickerOpen((v) => !v)}
              title="单元格 Wolai 背景色"
            >
              <Palette size={13} />
            </button>
            {colorPickerOpen && (
              <div
                className="cn-table-color-popover"
                onMouseDown={(e) => e.stopPropagation()}
              >
                <HighlightColorPicker
                  mode="bg"
                  selectedBgColor={activeBgColor}
                  onSelectBgColor={(colorKey) => {
                    updateCellAttr(activeRow, activeCol, {
                      bgColor: colorKey === "default" ? null : colorKey,
                    });
                    setColorPickerOpen(false);
                  }}
                />
              </div>
            )}
          </div>

          <span className="cn-table-tool-sep" />

          {/* Quick Row / Col Actions (especially convenient on mobile tap toolbar) */}
          <button
            type="button"
            className="cn-table-tool-btn"
            onClick={() => insertRowAt(activeRow + 1)}
            title="下方插入行"
          >
            +行
          </button>
          <button
            type="button"
            className="cn-table-tool-btn"
            disabled={rowCount <= 1}
            onClick={() => deleteRowAt(activeRow)}
            title="删除当前行"
          >
            -行
          </button>
          <button
            type="button"
            className="cn-table-tool-btn"
            onClick={() => insertColAt(activeCol + 1)}
            title="右侧插入列"
          >
            +列
          </button>
          <button
            type="button"
            className="cn-table-tool-btn"
            disabled={colCount <= 1}
            onClick={() => deleteColAt(activeCol)}
            title="删除当前列"
          >
            -列
          </button>

          {!isMobile && (
            <>
              <span className="cn-table-tool-sep" />
              <button
                type="button"
                className="cn-table-tool-btn"
                disabled={activeRow === 0}
                onClick={() => moveRow(activeRow, activeRow - 1)}
                title="上移当前行"
              >
                <ArrowUp size={12} />
              </button>
              <button
                type="button"
                className="cn-table-tool-btn"
                disabled={activeRow >= rowCount - 1}
                onClick={() => moveRow(activeRow, activeRow + 1)}
                title="下移当前行"
              >
                <ArrowDown size={12} />
              </button>
              <button
                type="button"
                className="cn-table-tool-btn"
                disabled={activeCol === 0}
                onClick={() => moveCol(activeCol, activeCol - 1)}
                title="左移当前列"
              >
                <ArrowLeft size={12} />
              </button>
              <button
                type="button"
                className="cn-table-tool-btn"
                disabled={activeCol >= colCount - 1}
                onClick={() => moveCol(activeCol, activeCol + 1)}
                title="右移当前列"
              >
                <ArrowRight size={12} />
              </button>
            </>
          )}
        </div>
      )}

      {/* Horizontal scroll wrapper with edge shadow indicators for mobile & wide tables */}
      <div
        className={`cn-table-scroll-shell ${scrollShadows.left ? "cn-table-shadow-left" : ""} ${scrollShadows.right ? "cn-table-shadow-right" : ""}`}
      >
        <div
          ref={scrollRef}
          className="cn-table-scroll-wrapper"
          onScroll={updateScrollShadows}
        >
          <div className="cn-table-canvas">
            {/* Column Header Handles (drag reorder + insert + delete + column resize) */}
            {showDesktopChrome && (
              <div className="cn-table-col-headers" contentEditable={false}>
                <div className="cn-table-corner-spacer" />
                {colWidths.map((w, colIdx) => (
                  <div
                    key={`col-h-${colIdx}`}
                    className="cn-table-col-handle"
                    style={{ width: `${w}px`, minWidth: `${w}px` }}
                    draggable
                    onDragStart={() => setDragState({ kind: "col", from: colIdx })}
                    onDragOver={(e) => e.preventDefault()}
                    onDrop={() => {
                      if (dragState?.kind === "col") {
                        moveCol(dragState.from, colIdx);
                      }
                      setDragState(null);
                    }}
                  >
                    <GripHorizontal size={12} className="cn-table-grip-icon" />
                    <button
                      type="button"
                      className="cn-table-mini-btn"
                      title="在此列左侧插入列"
                      onClick={() => insertColAt(colIdx)}
                    >
                      <Plus size={11} />
                    </button>
                    {colCount > 1 && (
                      <button
                        type="button"
                        className="cn-table-mini-btn cn-table-mini-btn--danger"
                        title="删除此列"
                        onClick={() => deleteColAt(colIdx)}
                      >
                        <Trash2 size={11} />
                      </button>
                    )}
                    <div
                      className="cn-table-col-resizer"
                      title="拖拽调整列宽"
                      onMouseDown={(e) => startColResize(colIdx, e)}
                    />
                  </div>
                ))}
              </div>
            )}

            <div className="cn-table-grid-row">
              {/* Row Handles (drag reorder + insert + delete) */}
              {showDesktopChrome && (
                <div className="cn-table-row-headers" contentEditable={false}>
                  {Array.from({ length: rowCount }, (_, rowIdx) => (
                    <div
                      key={`row-h-${rowIdx}`}
                      className="cn-table-row-handle"
                      draggable
                      onDragStart={() => setDragState({ kind: "row", from: rowIdx })}
                      onDragOver={(e) => e.preventDefault()}
                      onDrop={() => {
                        if (dragState?.kind === "row") {
                          moveRow(dragState.from, rowIdx);
                        }
                        setDragState(null);
                      }}
                    >
                      <GripVertical size={12} className="cn-table-grip-icon" />
                      {rowCount > 1 && (
                        <button
                          type="button"
                          className="cn-table-mini-btn cn-table-mini-btn--danger"
                          title="删除此行"
                          onClick={() => deleteRowAt(rowIdx)}
                        >
                          <Trash2 size={10} />
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              )}

              {/* Core ProseMirror Table */}
              <table className="cn-enhanced-table">
                <colgroup>
                  {colWidths.map((w, idx) => (
                    <col key={`col-${idx}`} style={{ width: `${w}px` }} />
                  ))}
                </colgroup>
                <NodeViewContent as="tbody" />
              </table>

              {/* Right-side Hover `+` Button to Append Column */}
              {showDesktopChrome && (
                <button
                  type="button"
                  contentEditable={false}
                  className="cn-table-add-col-edge"
                  title="右侧新增一列"
                  onClick={() => insertColAt(colCount)}
                >
                  <Plus size={14} />
                </button>
              )}
            </div>

            {/* Bottom Hover `+` Button to Append Row */}
            {showDesktopChrome && (
              <button
                type="button"
                contentEditable={false}
                className="cn-table-add-row-edge"
                title="下方新增一行"
                onClick={() => insertRowAt(rowCount)}
              >
                <Plus size={14} />
                <span>新增行</span>
              </button>
            )}
          </div>
        </div>
      </div>
    </NodeViewWrapper>
  );
}
