export const MAX_TTL_MINUTES = 365 * 24 * 60;
export const DURATIONS = new Map([
  [30, "30 分钟"], [60, "1 小时"], [1440, "1 天"], [10080, "7 天"],
  [43200, "30 天"], [MAX_TTL_MINUTES, "1 年（365 天）"],
]);
export const UNITS = { minutes: 1, hours: 60, days: 1440 } as const;
export type DurationUnit = keyof typeof UNITS;
export const PERMISSIONS = [
  { id: "read", label: "读取", detail: "列出、搜索并读取笔记" },
  { id: "write", label: "写入", detail: "新建页面或追加正文，不能删除" },
  { id: "export", label: "导出", detail: "读取单页并导出 Markdown" },
] as const;
export type Permission = (typeof PERMISSIONS)[number]["id"];

export function durationMinutes(value: string, unit: DurationUnit): number | null {
  if (!/^\d+$/.test(value)) return null;
  const minutes = Number(value) * UNITS[unit];
  return minutes >= 1 && minutes <= MAX_TTL_MINUTES ? minutes : null;
}

export function durationFields(minutes: number) {
  const unit = minutes % UNITS.days === 0 ? "days" : minutes % UNITS.hours === 0 ? "hours" : "minutes";
  return {
    preset: DURATIONS.has(minutes) ? String(minutes) : "custom",
    unit: unit as DurationUnit,
    value: String(minutes / UNITS[unit]),
  };
}

// A one-year timeout overflows the signed 32-bit delay used by browsers.
// Recheck the absolute deadline every day and after each wake-up.
export function scheduleExpiry(deadline: number, expire: () => void) {
  let timer: ReturnType<typeof setTimeout>;
  const tick = () => {
    const remaining = deadline - Date.now();
    if (remaining <= 0) expire();
    else timer = setTimeout(tick, Math.min(remaining, 86_400_000));
  };
  tick();
  return () => clearTimeout(timer);
}
