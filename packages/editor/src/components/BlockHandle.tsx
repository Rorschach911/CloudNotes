import React, { useEffect, useState } from "react";
import type { Editor } from "@tiptap/react";
import type { BlockColorKey } from "@cloudnotes/shared-types";
import { HighlightColorPicker } from "@cloudnotes/ui";
import {
  ArrowDown,
  ArrowUp,
  Copy,
  Focus,
  GripVertical,
  Link,
  Palette,
  Plus,
  RefreshCw,
  Repeat2,
  Trash2,
} from "lucide-react";
import { ulid } from "ulid";

interface HoveredBlockInfo {
  index: number;
  pos: number;
  blockId: string;
  top: number;
}

export interface BlockHandleProps {
  editor: Editor;
  containerRef: React.RefObject<HTMLDivElement | null>;
  pageId: string;
  onCopyBlockLink?: (pageId: string, blockId: string) => void;
  onZoomBlock?: (blockId: string | null) => void;
}

export function BlockHandle({
  editor,
  containerRef,
  pageId,
  onCopyBlockLink,
  onZoomBlock,
}: BlockHandleProps) {
  const [hovered, setHovered] = useState<HoveredBlockInfo | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [subMenu, setSubMenu] = useState<"none" | "turnInto" | "color">("none");
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [dropLineTop, setDropLineTop] = useState<number | null>(null);

  useEffect(() => {
    const container = containerRef.current;
    if (!container || !editor.isEditable) return;

    const findTopLevelBlockAtY = (clientY: number): HoveredBlockInfo | null => {
      const containerRect = container.getBoundingClientRect();
      const doc = editor.state.doc;
      let offset = 0;

      for (let i = 0; i < doc.childCount; i++) {
        const child = doc.child(i);
        const dom = editor.view.nodeDOM(offset);
        if (dom instanceof HTMLElement) {
          const rect = dom.getBoundingClientRect();
          if (clientY >= rect.top - 4 && clientY <= rect.bottom + 4) {
            return {
              index: i,
              pos: offset,
              blockId: String(child.attrs?.blockId ?? ""),
              top: rect.top - containerRect.top + container.scrollTop,
            };
          }
        }
        offset += child.nodeSize;
      }
      return null;
    };

    const onMouseMove = (e: MouseEvent) => {
      if (menuOpen) return;
      const hit = findTopLevelBlockAtY(e.clientY);
      if (hit) setHovered(hit);
    };

    const onMouseLeave = () => {
      if (!menuOpen) setHovered(null);
    };

    const onDragOver = (e: DragEvent) => {
      if (dragIndex === null) return;
      e.preventDefault();
      const hit = findTopLevelBlockAtY(e.clientY);
      if (hit) setDropLineTop(hit.top);
    };

    const onDrop = (e: DragEvent) => {
      if (dragIndex === null) return;
      e.preventDefault();
      const hit = findTopLevelBlockAtY(e.clientY);
      setDropLineTop(null);
      if (hit && hit.index !== dragIndex) {
        reorderTopLevelBlock(dragIndex, hit.index);
      }
      setDragIndex(null);
    };

    container.addEventListener("mousemove", onMouseMove);
    container.addEventListener("mouseleave", onMouseLeave);
    container.addEventListener("dragover", onDragOver);
    container.addEventListener("drop", onDrop);
    return () => {
      container.removeEventListener("mousemove", onMouseMove);
      container.removeEventListener("mouseleave", onMouseLeave);
      container.removeEventListener("dragover", onDragOver);
      container.removeEventListener("drop", onDrop);
    };
  }, [editor, containerRef, menuOpen, dragIndex]);

  const reorderTopLevelBlock = (fromIdx: number, toIdx: number) => {
    const doc = editor.state.doc;
    if (fromIdx < 0 || toIdx < 0 || fromIdx >= doc.childCount || toIdx >= doc.childCount || fromIdx === toIdx) {
      return;
    }

    let fromPos = 0;
    for (let i = 0; i < fromIdx; i++) fromPos += doc.child(i).nodeSize;
    const movingNode = doc.child(fromIdx);

    const tr = editor.state.tr;
    tr.delete(fromPos, fromPos + movingNode.nodeSize);

    // Recompute insertion offset in post-delete doc
    let insertPos = 0;
    const targetIdx = toIdx > fromIdx ? toIdx : toIdx;
    for (let i = 0; i < targetIdx && i < tr.doc.childCount; i++) {
      insertPos += tr.doc.child(i).nodeSize;
    }
    tr.insert(insertPos, movingNode);
    editor.view.dispatch(tr);
  };

  const withHoveredNode = (
    fn: (node: import("@tiptap/pm/model").Node, pos: number, index: number) => void,
  ) => {
    if (!hovered) return;
    const doc = editor.state.doc;
    if (hovered.index < 0 || hovered.index >= doc.childCount) return;
    let pos = 0;
    for (let i = 0; i < hovered.index; i++) pos += doc.child(i).nodeSize;
    fn(doc.child(hovered.index), pos, hovered.index);
    setMenuOpen(false);
    setSubMenu("none");
  };

  const handleDuplicate = () => {
    withHoveredNode((node, pos) => {
      const json = node.toJSON();
      const stripIds = (n: Record<string, unknown>): Record<string, unknown> => {
        const next: Record<string, unknown> = { ...n };
        if (next.attrs && typeof next.attrs === "object" && "blockId" in (next.attrs as Record<string, unknown>)) {
          next.attrs = { ...(next.attrs as Record<string, unknown>), blockId: ulid() };
        }
        if (Array.isArray(next.content)) {
          next.content = next.content.map((c) => stripIds(c as Record<string, unknown>));
        }
        return next;
      };
      editor
        .chain()
        .focus()
        .insertContentAt(pos + node.nodeSize, stripIds(json))
        .run();
    });
  };

  const handleDelete = () => {
    withHoveredNode((node, pos) => {
      const tr = editor.state.tr.delete(pos, pos + node.nodeSize);
      editor.view.dispatch(tr);
      setHovered(null);
    });
  };

  const handleInsertBelow = () => {
    withHoveredNode((node, pos) => {
      editor
        .chain()
        .focus()
        .insertContentAt(pos + node.nodeSize, {
          type: "paragraph",
          attrs: { blockId: ulid() },
        })
        .setTextSelection(pos + node.nodeSize + 1)
        .run();
    });
  };

  const handleTurnInto = (target: string) => {
    withHoveredNode((_node, pos) => {
      const chain = editor.chain().focus().setTextSelection(pos + 1);
      switch (target) {
        case "paragraph":
          chain.setParagraph().run();
          break;
        case "h1":
          chain.setHeading({ level: 1 }).run();
          break;
        case "h2":
          chain.setHeading({ level: 2 }).run();
          break;
        case "h3":
          chain.setHeading({ level: 3 }).run();
          break;
        case "bullet":
          chain.toggleBulletList().run();
          break;
        case "ordered":
          chain.toggleOrderedList().run();
          break;
        case "todo":
          chain.toggleTaskList().run();
          break;
        case "quote":
          chain.toggleBlockquote().run();
          break;
        case "code":
          chain.toggleCodeBlock().run();
          break;
        case "callout":
          chain.wrapIn("callout", { blockId: ulid(), icon: "💡", bgColor: "blue" }).run();
          break;
        case "toggle":
          chain.wrapIn("toggleBlock", { blockId: ulid(), summary: "", collapsed: false }).run();
          break;
        default:
          break;
      }
    });
  };

  const handleApplyColor = (patch: { textColor?: BlockColorKey; bgColor?: BlockColorKey }) => {
    withHoveredNode((node, pos) => {
      const tr = editor.state.tr.setNodeMarkup(pos, undefined, {
        ...node.attrs,
        ...(patch.textColor !== undefined
          ? { textColor: patch.textColor === "default" ? null : patch.textColor }
          : {}),
        ...(patch.bgColor !== undefined
          ? { bgColor: patch.bgColor === "default" ? null : patch.bgColor }
          : {}),
      });
      editor.view.dispatch(tr);
    });
  };

  const handleConvertToSynced = () => {
    withHoveredNode((node, pos) => {
      if (node.type.name === "syncedBlock") return;
      const syncedType = editor.schema.nodes.syncedBlock;
      if (!syncedType) return;
      const wrapped = syncedType.create({ blockId: ulid(), sourceBlockId: null }, node);
      const tr = editor.state.tr.replaceWith(pos, pos + node.nodeSize, wrapped);
      editor.view.dispatch(tr);
    });
  };

  const handleCopyLink = () => {
    if (!hovered?.blockId) return;
    const link = `cloudnotes://block/${pageId}/${hovered.blockId}`;
    void navigator.clipboard?.writeText(link).catch(() => {});
    onCopyBlockLink?.(pageId, hovered.blockId);
    setMenuOpen(false);
  };

  if (!editor.isEditable || !hovered) return null;

  return (
    <>
      {dropLineTop !== null && (
        <div className="cn-block-drop-line" style={{ top: dropLineTop }} />
      )}

      <div
        className="cn-block-handle-gutter"
        style={{ top: hovered.top }}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <button
          type="button"
          className="cn-handle-btn"
          title="在下方插入新块"
          onClick={handleInsertBelow}
        >
          <Plus size={14} />
        </button>

        <button
          type="button"
          className="cn-handle-btn cn-handle-grip"
          title="拖拽排序 / 点击打开块操作菜单"
          draggable
          onDragStart={(e) => {
            setDragIndex(hovered.index);
            e.dataTransfer.effectAllowed = "move";
            e.dataTransfer.setData("text/plain", hovered.blockId);
          }}
          onDragEnd={() => {
            setDragIndex(null);
            setDropLineTop(null);
          }}
          onClick={() => {
            setMenuOpen((v) => !v);
            setSubMenu("none");
          }}
        >
          <GripVertical size={14} />
        </button>

        {menuOpen && (
          <div className="cn-block-action-menu" onMouseDown={(e) => e.stopPropagation()}>
            <button type="button" className="cn-menu-row" onClick={handleDuplicate}>
              <Copy size={14} /> 创建副本
            </button>
            <button
              type="button"
              className="cn-menu-row"
              onClick={() => setSubMenu(subMenu === "turnInto" ? "none" : "turnInto")}
            >
              <Repeat2 size={14} /> 转换为...
            </button>
            {subMenu === "turnInto" && (
              <div className="cn-menu-sublist">
                {[
                  ["paragraph", "正文段落"],
                  ["h1", "一级标题 H1"],
                  ["h2", "二级标题 H2"],
                  ["h3", "三级标题 H3"],
                  ["bullet", "无序列表"],
                  ["ordered", "有序列表"],
                  ["todo", "待办清单"],
                  ["toggle", "折叠块"],
                  ["quote", "引用块"],
                  ["callout", "高亮提示框"],
                  ["code", "代码块"],
                ].map(([key, label]) => (
                  <button
                    key={key}
                    type="button"
                    className="cn-menu-row cn-menu-row--indent"
                    onClick={() => handleTurnInto(key)}
                  >
                    {label}
                  </button>
                ))}
              </div>
            )}

            <button
              type="button"
              className="cn-menu-row"
              onClick={() => setSubMenu(subMenu === "color" ? "none" : "color")}
            >
              <Palette size={14} /> 颜色与高亮
            </button>
            {subMenu === "color" && (
              <div style={{ padding: "4px 6px" }}>
                <HighlightColorPicker
                  mode="both"
                  onSelectTextColor={(c) => handleApplyColor({ textColor: c })}
                  onSelectBgColor={(c) => handleApplyColor({ bgColor: c })}
                />
              </div>
            )}

            <button type="button" className="cn-menu-row" onClick={handleCopyLink}>
              <Link size={14} /> 复制块链接
            </button>
            <button type="button" className="cn-menu-row" onClick={handleConvertToSynced}>
              <RefreshCw size={14} /> 转为同步块
            </button>
            {onZoomBlock && hovered.blockId && (
              <button
                type="button"
                className="cn-menu-row"
                onClick={() => {
                  onZoomBlock(hovered.blockId);
                  setMenuOpen(false);
                }}
              >
                <Focus size={14} /> 聚焦到此块 (Zoom-in)
              </button>
            )}

            <div className="cn-menu-divider" />

            <button
              type="button"
              className="cn-menu-row"
              disabled={hovered.index === 0}
              onClick={() => {
                reorderTopLevelBlock(hovered.index, hovered.index - 1);
                setMenuOpen(false);
              }}
            >
              <ArrowUp size={14} /> 上移 (Alt+↑)
            </button>
            <button
              type="button"
              className="cn-menu-row"
              disabled={hovered.index >= editor.state.doc.childCount - 1}
              onClick={() => {
                reorderTopLevelBlock(hovered.index, hovered.index + 1);
                setMenuOpen(false);
              }}
            >
              <ArrowDown size={14} /> 下移 (Alt+↓)
            </button>

            <div className="cn-menu-divider" />

            <button
              type="button"
              className="cn-menu-row cn-menu-row--danger"
              onClick={handleDelete}
            >
              <Trash2 size={14} /> 删除块
            </button>
          </div>
        )}
      </div>
    </>
  );
}
