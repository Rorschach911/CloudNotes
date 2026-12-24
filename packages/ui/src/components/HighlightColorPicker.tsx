import React from "react";
import type { BlockColorKey } from "@cloudnotes/shared-types";
import { WOLAI_HIGHLIGHT_COLORS } from "../theme";

export interface HighlightColorPickerProps {
  mode?: "both" | "bg" | "text";
  selectedTextColor?: BlockColorKey | string | null;
  selectedBgColor?: BlockColorKey | string | null;
  onSelectTextColor?: (colorKey: BlockColorKey) => void;
  onSelectBgColor?: (colorKey: BlockColorKey) => void;
  className?: string;
}

export function HighlightColorPicker({
  mode = "both",
  selectedTextColor = "default",
  selectedBgColor = "default",
  onSelectTextColor,
  onSelectBgColor,
  className = "",
}: HighlightColorPickerProps) {
  return (
    <div className={`cn-color-picker ${className}`.trim()}>
      {(mode === "both" || mode === "text") && onSelectTextColor && (
        <div>
          <div className="cn-color-picker-section-title">文字颜色</div>
          <div className="cn-color-picker-grid">
            {WOLAI_HIGHLIGHT_COLORS.map((color) => {
              const active = selectedTextColor === color.key || (color.key === "default" && !selectedTextColor);
              return (
                <button
                  key={`text-${color.key}`}
                  type="button"
                  title={color.label}
                  aria-label={`文字颜色：${color.label}`}
                  onClick={() => onSelectTextColor(color.key)}
                  className={`cn-color-swatch ${active ? "cn-color-swatch--active" : ""}`.trim()}
                  style={{
                    color: color.textVar,
                    background: "var(--cn-bg-surface)",
                  }}
                >
                  A
                </button>
              );
            })}
          </div>
        </div>
      )}

      {(mode === "both" || mode === "bg") && onSelectBgColor && (
        <div>
          <div className="cn-color-picker-section-title">背景高亮（Wolai 10 色）</div>
          <div className="cn-color-picker-grid">
            {WOLAI_HIGHLIGHT_COLORS.map((color) => {
              const active = selectedBgColor === color.key || (color.key === "default" && !selectedBgColor);
              return (
                <button
                  key={`bg-${color.key}`}
                  type="button"
                  title={color.label}
                  aria-label={`背景高亮：${color.label}`}
                  onClick={() => onSelectBgColor(color.key)}
                  className={`cn-color-swatch ${active ? "cn-color-swatch--active" : ""}`.trim()}
                  style={{
                    background: color.key === "default" ? "var(--cn-bg-surface)" : color.bgVar,
                    color: color.key === "default" ? "var(--cn-text-muted)" : color.textVar,
                  }}
                >
                  {color.key === "default" ? "∅" : "A"}
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
