import { passwordClasses } from "./password";
import type { HighlightSpan } from "@cloudnotes/shared-types";

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let idx = 0;
  let val = bytes;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx++;
  }
  return `${val < 10 && idx > 0 ? val.toFixed(1) : Math.round(val)} ${units[idx]}`;
}

export function formatDateTime(ts: number | null | undefined): string {
  if (!ts) return "—";
  const ms = ts < 1e12 ? ts * 1000 : ts;
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatRelativeTime(ts: number | null | undefined): string {
  if (!ts) return "从未";
  const ms = ts < 1e12 ? ts * 1000 : ts;
  const diffSec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (diffSec < 60) return "刚刚";
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)} 小时前`;
  if (diffSec < 86400 * 7) return `${Math.floor(diffSec / 86400)} 天前`;
  return formatDateTime(ts);
}

export interface TextSegment {
  text: string;
  highlighted: boolean;
}

/**
 * Splits a snippet using UTF-16 code unit highlight spans from `cn-search`.
 */
export function splitHighlightedSegments(
  text: string,
  highlights: HighlightSpan[] | undefined,
): TextSegment[] {
  if (!text) return [];
  if (!highlights || highlights.length === 0) {
    return [{ text, highlighted: false }];
  }

  const normalized = [...highlights]
    .filter((s) => s.end > s.start && s.start < text.length)
    .map((s) => ({
      start: Math.max(0, Math.min(text.length, s.start)),
      end: Math.max(0, Math.min(text.length, s.end)),
    }))
    .sort((a, b) => a.start - b.start);

  if (normalized.length === 0) {
    return [{ text, highlighted: false }];
  }

  const merged: HighlightSpan[] = [];
  for (const span of normalized) {
    const prev = merged[merged.length - 1];
    if (prev && span.start <= prev.end) {
      prev.end = Math.max(prev.end, span.end);
    } else {
      merged.push({ ...span });
    }
  }

  const segments: TextSegment[] = [];
  let cursor = 0;
  for (const span of merged) {
    if (span.start > cursor) {
      segments.push({ text: text.slice(cursor, span.start), highlighted: false });
    }
    segments.push({ text: text.slice(span.start, span.end), highlighted: true });
    cursor = span.end;
  }
  if (cursor < text.length) {
    segments.push({ text: text.slice(cursor), highlighted: false });
  }
  return segments;
}

export interface PasswordStrength {
  score: 0 | 1 | 2 | 3 | 4;
  label: string;
  color: string;
  checks: ReturnType<typeof passwordClasses>;
}

export function evaluatePasswordStrength(password: string): PasswordStrength {
  const checks = passwordClasses(password);
  const { minLength, ...classes } = checks;
  const count = Object.values(classes).filter(Boolean).length;
  if (!password) {
    return { score: 0, label: "请输入主密码", color: "var(--cn-text-muted)", checks };
  }
  if (!minLength) {
    return { score: 1, label: "至少 12 个字符", color: "var(--cn-danger)", checks };
  }
  if (count < 3) {
    return { score: 2, label: "至少包含三类字符", color: "var(--cn-warning)", checks };
  }
  return { score: count === 4 ? 4 : 3, label: "符合要求", color: "var(--cn-success)", checks };
}

export type MediaCategory = "pdf" | "image" | "audio" | "video" | "other";

export function detectMediaCategory(mimeType: string, filename: string): MediaCategory {
  const mime = (mimeType || "").toLowerCase();
  const ext = (filename.split(".").pop() || "").toLowerCase();

  if (mime === "application/pdf" || ext === "pdf") return "pdf";
  if (
    mime.startsWith("image/") ||
    ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif"].includes(ext)
  ) {
    return "image";
  }
  if (
    mime.startsWith("audio/") ||
    ["mp3", "wav", "ogg", "m4a", "flac", "aac", "opus"].includes(ext)
  ) {
    return "audio";
  }
  if (mime.startsWith("video/") || ["mp4", "webm", "mov", "mkv", "m4v"].includes(ext)) {
    return "video";
  }
  return "other";
}

export const WORKSPACE_ACCENT_PRESETS = [
  "#2563eb",
  "#7c3aed",
  "#0f766e",
  "#d97706",
  "#dc2626",
  "#db2777",
  "#16a34a",
  "#475569",
];

export const EMOJI_PRESETS = [
  "📝",
  "📓",
  "📚",
  "🗂️",
  "💡",
  "🔐",
  "🚀",
  "🎯",
  "🧪",
  "🎨",
  "🌿",
  "📌",
  "📅",
  "💼",
  "🧠",
  "✨",
  "📄",
  "📁",
  "⚡",
  "🌍",
];

export const COVER_GRADIENT_PRESETS = [
  { id: "aurora", label: "极光蓝", css: "linear-gradient(120deg, #1d4ed8 0%, #7c3aed 55%, #0ea5e9 100%)" },
  { id: "warm-paper", label: "暖纸金", css: "linear-gradient(120deg, #d97706 0%, #f59e0b 50%, #fde68a 100%)" },
  { id: "forest", label: "森系绿", css: "linear-gradient(120deg, #0f766e 0%, #16a34a 60%, #86efac 100%)" },
  { id: "rose", label: "晚霞粉", css: "linear-gradient(120deg, #be185d 0%, #f43f5e 55%, #fda4af 100%)" },
  { id: "slate", label: "深空灰", css: "linear-gradient(120deg, #0f172a 0%, #334155 60%, #64748b 100%)" },
];
