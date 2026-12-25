import React, { useEffect, useMemo, useRef, useState } from "react";
import type { Editor } from "@tiptap/react";
import {
  filterSlashMenuItems,
  type SlashActionContext,
  type SlashMenuItem,
} from "./slashMenuItems";

export interface SlashTriggerState {
  active: boolean;
  query: string;
  range: { from: number; to: number };
  coords: { top: number; left: number };
}

export interface SlashCommandMenuProps {
  editor: Editor;
  trigger: SlashTriggerState | null;
  onClose: () => void;
  actionContext?: SlashActionContext;
}

export function SlashCommandMenu({
  editor,
  trigger,
  onClose,
  actionContext,
}: SlashCommandMenuProps) {
  const [selectedIndex, setSelectedIndex] = useState(0);
  const menuRef = useRef<HTMLDivElement>(null);

  const items = useMemo(
    () => (trigger ? filterSlashMenuItems(trigger.query) : []),
    [trigger],
  );

  useEffect(() => {
    setSelectedIndex(0);
  }, [trigger?.query]);

  const executeItem = (item: SlashMenuItem) => {
    if (!trigger) return;
    editor
      .chain()
      .focus()
      .deleteRange(trigger.range)
      .run();
    onClose();
    item.action(editor, actionContext);
  };

  useEffect(() => {
    if (!trigger?.active) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSelectedIndex((prev) => (items.length > 0 ? (prev + 1) % items.length : 0));
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setSelectedIndex((prev) =>
          items.length > 0 ? (prev - 1 + items.length) % items.length : 0,
        );
      } else if (e.key === "Enter") {
        if (items[selectedIndex]) {
          e.preventDefault();
          e.stopPropagation();
          executeItem(items[selectedIndex]);
        }
      } else if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };

    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [trigger, items, selectedIndex]);

  useEffect(() => {
    if (!trigger?.active) return;
    const handleOutsideMouseDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    document.addEventListener("mousedown", handleOutsideMouseDown, true);
    return () => document.removeEventListener("mousedown", handleOutsideMouseDown, true);
  }, [trigger?.active, onClose]);

  if (!trigger?.active) return null;

  return (
    <div
      ref={menuRef}
      className="cn-slash-menu"
      style={{
        top: trigger.coords.top,
        left: trigger.coords.left,
      }}
      onMouseDown={(e) => e.preventDefault()}
    >
      <div className="cn-slash-menu-header">
        <span>插入块</span>
        <span className="cn-slash-menu-hint">支持中文与拼音首字母（如 /dm /bg /gl）</span>
      </div>
      {items.length === 0 ? (
        <div className="cn-slash-menu-empty">未找到匹配的块类型</div>
      ) : (
        <div className="cn-slash-menu-list">
          {items.map((item, idx) => (
            <button
              key={item.id}
              type="button"
              className={`cn-slash-menu-item ${idx === selectedIndex ? "cn-slash-menu-item--active" : ""}`}
              onMouseEnter={() => setSelectedIndex(idx)}
              onClick={() => executeItem(item)}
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
  );
}
