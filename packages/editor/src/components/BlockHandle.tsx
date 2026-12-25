import React, { useEffect, useMemo, useRef, useState } from "react";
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
import {
  filterSlashMenuItems,
  type SlashActionContext,
  type SlashMenuItem,
} from "./slashMenuItems";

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
  actionContext?: SlashActionContext;
}

export function BlockHandle({
  editor,
  containerRef,
  pageId,
  onCopyBlockLink,
  onZoomBlock,
  actionContext,
}: BlockHandleProps) {
  const [hovered, setHovered] = useState<HoveredBlockInfo | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [insertMenuOpen, setInsertMenuOpen] = useState(false);
  const [insertQuery, setInsertQuery] = useState("");
  const [insertSelectedIdx, setInsertSelectedIdx] = useState(0);
  const [subMenu, setSubMenu] = useState<"none" | "turnInto" | "color">("none");
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [dropLineTop, setDropLineTop] = useState<number | null>(null);
  const gutterRef = useRef<HTMLDivElement>(null);

  const insertItems = useMemo(() => filterSlashMenuItems(insertQuery), [insertQuery]);

  useEffect(() => {
    setInsertSelectedIdx(0);
  }, [insertQuery]);

  const anyMenuOpen = menuOpen || insertMenuOpen;

  useEffect(() => {
    if (!anyMenuOpen) return;
    const handleOutsideMouseDown = (e: MouseEvent) => {
      if (gutterRef.current && !gutterRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
        setInsertMenuOpen(false);
        setSubMenu("none");
        setInsertQuery("");
      }
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setMenuOpen(false);
        setInsertMenuOpen(false);
        setSubMenu("none");
        setInsertQuery("");
      }
    };
    document.addEventListener("mousedown", handleOutsideMouseDown, true);
    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("mousedown", handleOutsideMouseDown, true);
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [anyMenuOpen]);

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
      if (anyMenuOpen) return;
      const hit = findTopLevelBlockAtY(e.clientY);
      if (hit) setHovered(hit);
    };

    const onMouseLeave = () => {
      if (!anyMenuOpen) setHovered(null);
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
  }, [editor, containerRef, anyMenuOpen, dragIndex]);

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
    setInsertMenuOpen(false);
    setSubMenu("none");
    setInsertQuery("");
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

  const handleInsertSlashItemBelow = (item: SlashMenuItem) => {
    withHoveredNode((node, pos) => {
      const insertPos = pos + node.nodeSize;
      editor
        .chain()
        .focus()
        .insertContentAt(insertPos, {
          type: "paragraph",
          attrs: { blockId: ulid() },
        })
        .setTextSelection(insertPos + 1)
        .run();

      if (item.id !== "paragraph") {
        item.action(editor, actionContext);
      }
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
        ref={gutterRef}
        className="cn-block-handle-gutter"
        style={{ top: hovered.top }}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <button
          type="button"
          className="cn-handle-btn"
          title="在下方插入新块（支持表格、多维表、代码块、附件等全部格式）"
          aria-label="在下方插入新块"
          onClick={() => {
            setMenuOpen(false);
            setSubMenu("none");
            setInsertQuery("");
            setInsertMenuOpen((v) => !v);
          }}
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
            setInsertMenuOpen(false);
            setInsertQuery("");
            setMenuOpen((v) => !v);
            setSubMenu("none");
          }}
        >
          <GripVertical size={14} />
        </button>

        {insertMenuOpen && (
          <div
            className="cn-slash-menu"
            style={{
              position: "absolute",
              top: 28,
              left: 0,
              width: 324,
              zIndex: 60,
            }}
            onMouseDown={(e) => e.stopPropagation()}
          >
            <div className="cn-slash-menu-header">
              <span>在下方新增块</span>
              <span className="cn-slash-menu-hint">支持中文与拼音（如 bg / dwb / dm）</span>
            </div>
            <div style={{ padding: "6px 8px", borderBottom: "1px solid var(--cn-border)" }}>
              <input
                type="text"
                autoFocus
                value={insertQuery}
                onChange={(e) => setInsertQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "ArrowDown") {
                    e.preventDefault();
                    setInsertSelectedIdx((prev) =>
                      insertItems.length > 0 ? (prev + 1) % insertItems.length : 0,
                    );
                  } else if (e.key === "ArrowUp") {
                    e.preventDefault();
                    setInsertSelectedIdx((prev) =>
                      insertItems.length > 0
                        ? (prev - 1 + insertItems.length) % insertItems.length
                        : 0,
                    );
                  } else if (e.key === "Enter") {
                    if (insertItems[insertSelectedIdx]) {
                      e.preventDefault();
                      handleInsertSlashItemBelow(insertItems[insertSelectedIdx]);
                    }
                  } else if (e.key === "Escape") {
                    e.preventDefault();
                    setInsertMenuOpen(false);
                    setInsertQuery("");
                  }
                }}
                placeholder="筛选块类型（表格、多维表、代码块、图片...）"
                style={{
                  width: "100%",
                  height: 28,
                  padding: "0 8px",
                  fontSize: 12,
                  borderRadius: 6,
                  border: "1px solid var(--cn-border)",
                  background: "var(--cn-bg-subtle)",
                  color: "var(--cn-text-primary)",
                  outline: "none",
                }}
              />
            </div>
            {insertItems.length === 0 ? (
              <div className="cn-slash-menu-empty">未找到匹配的块类型</div>
            ) : (
              <div className="cn-slash-menu-list" style={{ maxHeight: 300 }}>
                {insertItems.map((item, idx) => (
                  <button
                    key={item.id}
                    type="button"
                    className={`cn-slash-menu-item ${idx === insertSelectedIdx ? "cn-slash-menu-item--active" : ""}`}
                    onMouseEnter={() => setInsertSelectedIdx(idx)}
                    onClick={() => handleInsertSlashItemBelow(item)}
                  >
                    <span className="cn-slash-item-icon">{item.icon}</span>
                    <span className="cn-slash-item-text">
                      <span className="cn-slash-item-label">{item.label}</span>
                      <span className="cn-slash-item-desc">{item.description}</span>
                    </span>
                    <span className="cn-slash-item-cat">{item.category}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        )}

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
