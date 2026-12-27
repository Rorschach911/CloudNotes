import { formatDateTime } from "@/lib/format";
import type { WebUser } from "@/lib/web";

export const keyDurations = new Map([
  [60, "1 小时"], [1440, "1 天"], [7 * 1440, "7 天"], [30 * 1440, "30 天"],
  [90 * 1440, "90 天"], [365 * 1440, "1 年（365 天）"],
]);

export const localDeadline = (timestamp: number) => formatDateTime(timestamp).replace(" ", "T");

export function keyDeadline(preset: string, custom: string, now = Date.now()): number | null {
  if (preset === "never") return null;
  if (preset !== "custom") {
    const minutes = Number(preset);
    if (!keyDurations.has(minutes)) throw new Error("请选择密钥有效期。");
    return now + minutes * 60_000;
  }
  // Reject invalid local dates that the Date constructor normalizes silently.
  const timestamp = new Date(custom).getTime();
  if (!Number.isFinite(timestamp) || localDeadline(timestamp) !== custom
      || timestamp <= now || timestamp > 253_402_300_799_999) {
    throw new Error("请选择未来的到期时间。");
  }
  return timestamp;
}

export function keyExpired(user: WebUser) {
  return user.key_expires_at != null && user.key_expires_at <= Date.now();
}
