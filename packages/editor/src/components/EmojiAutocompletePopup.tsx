import React, { useEffect, useMemo, useRef, useState } from "react";
import type { Editor } from "@tiptap/react";
import {
  EMOJI_CATALOG,
  getRecentEmojis,
  recordRecentEmoji,
  searchEmojis,
  type EmojiEntry,
} from "@cloudnotes/ui";

export interface EmojiTriggerState {
  active: boolean;
  query: string;
  range: { from: number; to: number };
  coords: { top: number; left: number };
}

export interface EmojiAutocompletePopupProps {
  editor: Editor;
  trigger: EmojiTriggerState | null;
  onClose: () => void;
}

export function EmojiAutocompletePopup({
  editor,
  trigger,
  onClose,
}: EmojiAutocompletePopupProps) {
  const [selectedIndex, setSelectedIndex] = useState(0);
  const menuRef = useRef<HTMLDivElement>(null);

  const items: EmojiEntry[] = useMemo(() => {
    if (!trigger) return [];
    const q = trigger.query.trim();
    if (q) {
      return searchEmojis(q, 24);
    }
    const recents = getRecentEmojis();
    const recentEntries = recents
      .map((em) => EMOJI_CATALOG.find((x) => x.emoji === em))
      .filter((x): x is EmojiEntry => Boolean(x));
    const seen = new Set(recentEntries.map((e) => e.emoji));
    const rest = EMOJI_CATALOG.filter((e) => !seen.has(e.emoji));
    return [...recentEntries, ...rest].slice(0, 24);
  }, [trigger]);

  useEffect(() => {
    setSelectedIndex(0);
  }, [trigger?.query]);

  const insertEmoji = (entry: EmojiEntry) => {
    if (!trigger) return;
    recordRecentEmoji(entry.emoji);
    editor
      .chain()
      .focus()
      .deleteRange(trigger.range)
      .insertContent(`${entry.emoji} `)
      .run();
    onClose();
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
      } else if (e.key === "Enter" || e.key === "Tab") {
        if (items[selectedIndex]) {
          e.preventDefault();
          e.stopPropagation();
          insertEmoji(items[selectedIndex]);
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
        width: 296,
      }}
      onMouseDown={(e) => e.preventDefault()}
    >
      <div className="cn-slash-menu-header">
        <span>😊 表情符号</span>
        <span className="cn-slash-menu-hint">
          {trigger.query ? `:${trigger.query}` : "输入 :关键词 快速检索"}
        </span>
      </div>
      {items.length === 0 ? (
        <div className="cn-slash-menu-empty">未找到匹配的表情（试试 :huo / :rocket / :笑）</div>
      ) : (
        <div className="cn-slash-menu-list" style={{ maxHeight: 248 }}>
          {items.map((item, idx) => (
            <button
              key={`${item.category}-${item.emoji}`}
              type="button"
              className={`cn-slash-menu-item ${idx === selectedIndex ? "cn-slash-menu-item--active" : ""}`}
              onMouseEnter={() => setSelectedIndex(idx)}
              onClick={() => insertEmoji(item)}
            >
              <span className="cn-slash-item-icon" style={{ fontSize: 18 }}>
                {item.emoji}
              </span>
              <span className="cn-slash-item-text">
                <span className="cn-slash-item-label">{item.name}</span>
                <span className="cn-slash-item-desc">:{item.keywords[0] ?? item.name}:</span>
              </span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
