export type TaskRepeat = "daily" | "weekly" | "monthly";
export interface TaskSchedule {
  dueAt: number | null;
  repeat: TaskRepeat | null;
  remindMinutes: number | null;
}

/** Advance by calendar days, preserving local wall time across DST changes. */
export function nextTaskDue(dueAt: number, repeat: TaskRepeat, now = Date.now()): number {
  const date = new Date(dueAt);
  const start = new Date(Math.max(now, dueAt));
  if (repeat === "monthly") {
    const day = date.getDate();
    let months = Math.max(1, 12 * (start.getFullYear() - date.getFullYear()) + start.getMonth() - date.getMonth());
    const target = () => {
      const next = new Date(dueAt);
      next.setMonth(next.getMonth() + months + 1, 0);
      next.setDate(Math.min(day, next.getDate()));
      return next.getTime();
    };
    if (target() <= now) months++;
    return target();
  }
  const step = repeat === "weekly" ? 7 : 1;
  const days = Math.max(1, Math.floor((now - dueAt) / (86_400_000 * step)));
  date.setDate(date.getDate() + step * days);
  while (date.getTime() <= now) date.setDate(date.getDate() + step);
  return date.getTime();
}

export function taskSchedule(props: Record<string, unknown>): TaskSchedule {
  const dueAt = typeof props.dueAt === "number" && Number.isFinite(new Date(props.dueAt).getTime())
    ? props.dueAt : null;
  return {
    dueAt,
    repeat: dueAt && (props.repeat === "daily" || props.repeat === "weekly" || props.repeat === "monthly")
      ? props.repeat : null,
    remindMinutes: dueAt && typeof props.remindMinutes === "number" && Number.isFinite(props.remindMinutes) && props.remindMinutes >= 0
      ? props.remindMinutes : null,
  };
}
