import React from "react";
import type { ThemeMode } from "@cloudnotes/shared-types";
import { BookOpen, Monitor, Moon, Orbit, Sun } from "lucide-react";
import { THEME_OPTIONS } from "../theme";

export interface ThemeSwitcherProps {
  value: ThemeMode;
  onChange: (mode: ThemeMode) => void;
  compact?: boolean;
  variant?: "inline" | "preview" | "menu";
  className?: string;
}

const MODE_ICONS: Record<ThemeMode, React.ReactNode> = {
  light: <Sun size={14} />,
  warm: <BookOpen size={14} />,
  dark: <Moon size={14} />,
  klein: <Orbit size={14} />,
  system: <Monitor size={14} />,
};

export function ThemeSwitcher({
  value,
  onChange,
  compact = false,
  variant = "inline",
  className = "",
}: ThemeSwitcherProps) {
  const variantClass = variant === "inline" ? "" : `cn-theme-switcher--${variant}`;
  return (
    <div role="radiogroup" aria-label="外观主题" className={`cn-theme-switcher ${variantClass} ${className}`.trim()}>
      {THEME_OPTIONS.map((opt) => {
        const active = value === opt.mode;
        return (
          <button
            key={opt.mode}
            type="button"
            role="radio"
            aria-checked={active}
            title={opt.label}
            aria-label={opt.label}
            onClick={() => onChange(opt.mode)}
            className={`cn-theme-switcher-btn ${active ? "cn-theme-switcher-btn--active" : ""}`.trim()}
          >
            {variant === "preview" && (
              <span aria-hidden="true" data-theme={opt.mode} className="cn-theme-sample">
                <span />
              </span>
            )}
            {MODE_ICONS[opt.mode]}
            {!compact && <span>{variant === "inline" ? opt.shortLabel : opt.label}</span>}
          </button>
        );
      })}
    </div>
  );
}
