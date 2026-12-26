import type { BlockColorKey, ThemeMode } from "@cloudnotes/shared-types";

export interface WolaiColorDef {
  key: BlockColorKey;
  label: string;
  bgVar: string;
  textVar: string;
}

export const WOLAI_HIGHLIGHT_COLORS: readonly WolaiColorDef[] = [
  { key: "default", label: "默认", bgVar: "transparent", textVar: "var(--cn-text-primary)" },
  { key: "gray", label: "浅灰", bgVar: "var(--cn-hl-gray)", textVar: "var(--cn-text-gray)" },
  { key: "brown", label: "浅棕", bgVar: "var(--cn-hl-brown)", textVar: "var(--cn-text-brown)" },
  { key: "orange", label: "暖橙", bgVar: "var(--cn-hl-orange)", textVar: "var(--cn-text-orange)" },
  { key: "yellow", label: "柔黄", bgVar: "var(--cn-hl-yellow)", textVar: "var(--cn-text-yellow)" },
  { key: "green", label: "浅绿", bgVar: "var(--cn-hl-green)", textVar: "var(--cn-text-green)" },
  { key: "blue", label: "天蓝", bgVar: "var(--cn-hl-blue)", textVar: "var(--cn-text-blue)" },
  { key: "purple", label: "淡紫", bgVar: "var(--cn-hl-purple)", textVar: "var(--cn-text-purple)" },
  { key: "pink", label: "樱粉", bgVar: "var(--cn-hl-pink)", textVar: "var(--cn-text-pink)" },
  { key: "red", label: "浅红", bgVar: "var(--cn-hl-red)", textVar: "var(--cn-text-red)" },
  { key: "teal", label: "青绿", bgVar: "var(--cn-hl-teal)", textVar: "var(--cn-text-teal)" },
] as const;

export const WOLAI_TEXT_COLORS = WOLAI_HIGHLIGHT_COLORS;

export const THEME_OPTIONS: ReadonlyArray<{ mode: ThemeMode; label: string; shortLabel: string }> = [
  { mode: "light", label: "纯净白", shortLabel: "浅色" },
  { mode: "warm", label: "暖纸护眼", shortLabel: "暖纸" },
  { mode: "dark", label: "深邃暗夜", shortLabel: "暗夜" },
  { mode: "klein", label: "雾紫极光", shortLabel: "极光" },
  { mode: "system", label: "跟随系统", shortLabel: "自动" },
] as const;

export function getHighlightBgVar(colorKey?: string | null): string | undefined {
  if (!colorKey || colorKey === "default") return undefined;
  const found = WOLAI_HIGHLIGHT_COLORS.find((c) => c.key === colorKey);
  return found ? found.bgVar : colorKey;
}

export function getTextColorVar(colorKey?: string | null): string | undefined {
  if (!colorKey || colorKey === "default") return undefined;
  const found = WOLAI_HIGHLIGHT_COLORS.find((c) => c.key === colorKey);
  return found ? found.textVar : colorKey;
}

export function resolveTheme(mode: ThemeMode): Exclude<ThemeMode, "system"> {
  if (mode === "system") {
    if (typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: dark)").matches) {
      return "dark";
    }
    return "light";
  }
  return mode;
}

function hexToRgba(hex: string, alpha: number): string | null {
  const clean = hex.trim().replace(/^#/, "");
  if (!/^[0-9a-fA-F]{6}$/.test(clean)) return null;
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

export function applyTheme(mode: ThemeMode, accentColor?: string): void {
  if (typeof document === "undefined") return;
  const resolved = resolveTheme(mode);
  document.documentElement.dataset.theme = resolved;
  if (accentColor) {
    document.documentElement.style.setProperty("--cn-accent", accentColor);
    const soft = hexToRgba(accentColor, resolved === "dark" || resolved === "klein" ? 0.18 : 0.12);
    if (soft) {
      document.documentElement.style.setProperty("--cn-accent-soft", soft);
    }
  } else {
    document.documentElement.style.removeProperty("--cn-accent");
    document.documentElement.style.removeProperty("--cn-accent-soft");
  }
}
