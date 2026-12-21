import type { ThemeMode } from "@cloudnotes/shared-types";

export const WOLAI_HIGHLIGHT_COLORS = [
  { key: "default", label: "默认", bgVar: "transparent" },
  { key: "gray", label: "浅灰", bgVar: "var(--cn-hl-gray)" },
  { key: "brown", label: "浅棕", bgVar: "var(--cn-hl-brown)" },
  { key: "orange", label: "暖橙", bgVar: "var(--cn-hl-orange)" },
  { key: "yellow", label: "柔黄", bgVar: "var(--cn-hl-yellow)" },
  { key: "green", label: "浅绿", bgVar: "var(--cn-hl-green)" },
  { key: "blue", label: "天蓝", bgVar: "var(--cn-hl-blue)" },
  { key: "purple", label: "淡紫", bgVar: "var(--cn-hl-purple)" },
  { key: "pink", label: "樱粉", bgVar: "var(--cn-hl-pink)" },
  { key: "red", label: "浅红", bgVar: "var(--cn-hl-red)" },
  { key: "teal", label: "青绿", bgVar: "var(--cn-hl-teal)" },
] as const;

export function resolveTheme(mode: ThemeMode): "light" | "warm" | "dark" {
  if (mode === "system") {
    if (typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: dark)").matches) {
      return "dark";
    }
    return "light";
  }
  return mode;
}

export function applyTheme(mode: ThemeMode, accentColor?: string): void {
  if (typeof document === "undefined") return;
  const resolved = resolveTheme(mode);
  document.documentElement.dataset.theme = resolved;
  if (accentColor) {
    document.documentElement.style.setProperty("--cn-accent", accentColor);
  }
}
