import React, { useMemo, useState } from "react";
import {
  EMOJI_CATALOG,
  EMOJI_CATEGORIES,
  getRecentEmojis,
  recordRecentEmoji,
  searchEmojis,
  type EmojiCategoryId,
} from "./emojiData";

export interface EmojiPickerProps {
  onSelect: (emoji: string) => void;
  onRemove?: () => void;
  removeLabel?: string;
  autoFocusSearch?: boolean;
  className?: string;
}

export function EmojiPicker({
  onSelect,
  onRemove,
  removeLabel = "移除图标",
  autoFocusSearch = false,
  className = "",
}: EmojiPickerProps) {
  const [query, setQuery] = useState("");
  const [activeCategory, setActiveCategory] = useState<EmojiCategoryId>("smileys");
  const [recent, setRecent] = useState<string[]>(() => getRecentEmojis());

  const trimmed = query.trim();
  const visibleEntries = useMemo(() => {
    if (trimmed) {
      return searchEmojis(trimmed, 64);
    }
    return EMOJI_CATALOG.filter((item) => item.category === activeCategory);
  }, [trimmed, activeCategory]);

  const handlePick = (emoji: string) => {
    setRecent(recordRecentEmoji(emoji));
    onSelect(emoji);
  };

  return (
    <div
      className={`cn-emoji-picker ${className}`}
      style={{
        width: 312,
        padding: 8,
        display: "flex",
        flexDirection: "column",
        gap: 6,
        color: "var(--cn-text-primary)",
      }}
      onMouseDown={(e) => e.stopPropagation()}
    >
      {/* Search Bar */}
      <input
        type="text"
        value={query}
        autoFocus={autoFocusSearch}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="搜索表情（支持中文 / 拼音 / 英文，如 huo / 火箭）..."
        style={{
          width: "100%",
          height: 30,
          padding: "0 10px",
          fontSize: 12,
          borderRadius: 6,
          border: "1px solid var(--cn-border)",
          background: "var(--cn-bg-subtle)",
          color: "var(--cn-text-primary)",
          outline: "none",
        }}
      />

      {/* Category Tabs */}
      {!trimmed && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 2,
            borderBottom: "1px solid var(--cn-border)",
            paddingBottom: 4,
          }}
        >
          {EMOJI_CATEGORIES.map((cat) => {
            const active = cat.id === activeCategory;
            return (
              <button
                key={cat.id}
                type="button"
                title={cat.label}
                onClick={() => setActiveCategory(cat.id)}
                style={{
                  flex: 1,
                  height: 28,
                  borderRadius: 6,
                  border: "none",
                  cursor: "pointer",
                  fontSize: 15,
                  background: active ? "var(--cn-accent-soft)" : "transparent",
                  transition: "background 120ms ease",
                }}
              >
                {cat.icon}
              </button>
            );
          })}
        </div>
      )}

      {/* Recently Used */}
      {!trimmed && recent.length > 0 && (
        <div>
          <div
            style={{
              fontSize: 11,
              color: "var(--cn-text-muted)",
              marginBottom: 4,
              paddingLeft: 2,
            }}
          >
            最近使用
          </div>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(8, 1fr)",
              gap: 2,
            }}
          >
            {recent.slice(0, 8).map((em) => (
              <button
                key={`recent-${em}`}
                type="button"
                onClick={() => handlePick(em)}
                className="hover:bg-[var(--cn-bg-hover)]"
                style={{
                  height: 32,
                  borderRadius: 6,
                  border: "none",
                  background: "transparent",
                  cursor: "pointer",
                  fontSize: 18,
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                {em}
              </button>
            ))}
          </div>
        </div>
      )}

      {/* Category / Search Results Grid */}
      <div
        style={{
          fontSize: 11,
          color: "var(--cn-text-muted)",
          paddingLeft: 2,
        }}
      >
        {trimmed
          ? `搜索结果（${visibleEntries.length}）`
          : EMOJI_CATEGORIES.find((c) => c.id === activeCategory)?.label}
      </div>

      <div
        style={{
          maxHeight: 204,
          overflowY: "auto",
          display: "grid",
          gridTemplateColumns: "repeat(8, 1fr)",
          gap: 2,
        }}
      >
        {visibleEntries.length === 0 ? (
          <div
            style={{
              gridColumn: "1 / -1",
              padding: "20px 8px",
              textAlign: "center",
              fontSize: 12,
              color: "var(--cn-text-muted)",
            }}
          >
            未找到匹配的表情
          </div>
        ) : (
          visibleEntries.map((item) => (
            <button
              key={`${item.category}-${item.emoji}`}
              type="button"
              title={`${item.name} (${item.keywords[0] ?? ""})`}
              onClick={() => handlePick(item.emoji)}
              className="hover:bg-[var(--cn-bg-hover)]"
              style={{
                height: 32,
                borderRadius: 6,
                border: "none",
                background: "transparent",
                cursor: "pointer",
                fontSize: 18,
                display: "flex",
                alignItems: "center",
                justifyContent: "center",
              }}
            >
              {item.emoji}
            </button>
          ))
        )}
      </div>

      {onRemove && (
        <button
          type="button"
          onClick={onRemove}
          className="hover:bg-[var(--cn-bg-hover)]"
          style={{
            marginTop: 2,
            width: "100%",
            padding: "5px 8px",
            borderRadius: 6,
            border: "1px solid var(--cn-border)",
            background: "transparent",
            color: "var(--cn-text-muted)",
            fontSize: 12,
            cursor: "pointer",
          }}
        >
          {removeLabel}
        </button>
      )}
    </div>
  );
}
