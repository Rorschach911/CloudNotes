import React from "react";
import type { ThemeMode } from "@cloudnotes/shared-types";
import { BookOpen, Monitor, Moon, Sun } from "lucide-react";
import { THEME_OPTIONS } from "../theme";

export interface ThemeSwitcherProps {
  value: ThemeMode;
  onChange: (mode: ThemeMode) => void;
  compact?: boolean;
  className?: string;
}

const MODE_ICONS: Record<ThemeMode, React.ReactNode> = {
  light: <Sun size={14} />,
  warm: <BookOpen size={14} />,
  dark: <Moon size={14} />,
  system: <Monitor size={14} />,
};

export function ThemeSwitcher({
  value,
  onChange,
  compact = false,
  className = "",
}: ThemeSwitcherProps) {
  return (
    <div role="radiogroup" aria-label="外观主题" className={`cn-theme-switcher ${className}`.trim()}>
      {THEME_OPTIONS.map((opt) => {
        const active = value === opt.mode;
        return (
          <button
            key={opt.mode}
            type="button"
            role="radio"
            aria-checked={active}
            title={opt.label}
            onClick={() => onChange(opt.mode)}
            className={`cn-theme-switcher-btn ${active ? "cn-theme-switcher-btn--active" : ""}`.trim()}
          >
            {MODE_ICONS[opt.mode]}
            {!compact && <span>{opt.shortLabel}</span>}
          </button>
        );
      })}
    </div>
  );
}
