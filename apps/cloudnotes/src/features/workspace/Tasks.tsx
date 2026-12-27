import React, { useMemo, useState } from "react";
import { Bell, CalendarClock, CheckCheck, Repeat } from "lucide-react";
import { Button, Modal, useToast } from "@cloudnotes/ui";
import type { TaskSchedule } from "@cloudnotes/editor";
import { localDate, taskList, updateTask, type Task, type TaskFilter } from "@/lib/workbench";
import { formatDateTime } from "@/lib/format";
import { formatAppError } from "@/lib/ipc";
import { useTabsStore } from "@/stores/tabsStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { useWorkbench } from "./WorkbenchProvider";

const input = "w-full rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-app)] px-2 py-2 text-sm text-[var(--cn-text-primary)]";
const filters: Record<TaskFilter, string> = { open: "未完成", today: "今天及逾期", done: "已完成", all: "全部" };

function ScheduleForm({ task, onSave, close, busy }: {
  task: Task; onSave: (value: TaskSchedule) => void; close: () => void; busy: boolean;
}) {
  const [date, setDate] = useState(() => task.dueAt ? localDate(new Date(task.dueAt), true) : "");
  const [repeat, setRepeat] = useState(task.repeat);
  const [reminder, setReminder] = useState(task.remindMinutes);
  return (
    <Modal open title="安排待办" onClose={close}>
      <form className="space-y-4 px-1 py-2 text-sm" onSubmit={e => {
        e.preventDefault();
        onSave({ dueAt: date ? new Date(date).getTime() : null, repeat: date ? repeat : null, remindMinutes: date ? reminder : null });
      }}>
        <div className="line-clamp-2 font-medium">{task.block.plain_text}</div>
        <label className="block space-y-1"><span>截止时间</span>
          <input type="datetime-local" className={input} value={date} onChange={e => setDate(e.target.value)} />
        </label>
        <label className="block space-y-1"><span>重复</span>
          <select className={input} disabled={!date} value={repeat ?? ""} onChange={e => setRepeat(e.target.value as TaskSchedule["repeat"] || null)}>
            <option value="">不重复</option><option value="daily">每天</option>
            <option value="weekly">每周</option><option value="monthly">每月</option>
          </select>
        </label>
        <label className="block space-y-1"><span>应用内提醒</span>
          <select className={input} disabled={!date} value={reminder ?? ""} onChange={e => setReminder(e.target.value ? Number(e.target.value) : null)}>
            <option value="">不提醒</option><option value="0">截止时</option><option value="15">提前 15 分钟</option>
            <option value="60">提前 1 小时</option><option value="1440">提前 1 天</option>
          </select>
        </label>
        <p className="text-xs text-[var(--cn-text-muted)]">当前工作区打开并解锁时显示提醒。勾选重复待办后会更新至下一次截止时间。</p>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" size="sm" onClick={() => setDate("")}>清除安排</Button>
          <Button type="button" variant="secondary" size="sm" onClick={close}>取消</Button>
          <Button type="submit" size="sm" variant="primary" loading={busy}>保存</Button>
        </div>
      </form>
    </Modal>
  );
}

export function Tasks({ workspaceId, compact = false }: { workspaceId: string; compact?: boolean }) {
  const { data, today, refresh } = useWorkbench();
  const tree = useWorkspaceStore(s => s.pageTree);
  const openPage = useTabsStore(s => s.openPage);
  const { pushToast } = useToast();
  const [filter, setFilter] = useState<TaskFilter>(compact ? "today" : "open");
  const [schedule, setSchedule] = useState<Task | null>(null);
  const [busy, setBusy] = useState(false);
  const pages = useMemo(() => new Map(tree.map(n => [n.id, n])), [tree]);
  const tasks = useMemo(() => taskList(data?.tasks ?? [], filter, today), [data, filter, today]);

  const save = async (task: Task, value?: TaskSchedule) => {
    if (busy) return;
    setBusy(true);
    try {
      await updateTask(workspaceId, task, value);
      setSchedule(null);
      if (!value && task.repeat && !task.checked) pushToast({ title: "已安排下次待办", variant: "success" });
    } catch (err) {
      setSchedule(null);
      pushToast({ title: "待办更新失败", description: formatAppError(err), variant: "error" });
    } finally {
      await refresh();
      setBusy(false);
    }
  };

  return <div className="min-w-0">
    {!compact && <div className="mb-4 flex flex-wrap items-center gap-1">
      {(Object.keys(filters) as TaskFilter[]).map(f => (
        <button key={f} type="button" aria-pressed={filter === f} onClick={() => setFilter(f)}
          className={`rounded-md px-2.5 py-1.5 text-xs ${filter === f ? "bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]" : "hover:bg-[var(--cn-bg-hover)]"}`}>
          {filters[f]}
        </button>
      ))}
      <span className="ml-auto text-xs text-[var(--cn-text-muted)]">{tasks.length} 项</span>
    </div>}
    {!tasks.length && <div className="flex flex-col items-center gap-2 py-10 text-center text-xs text-[var(--cn-text-muted)]">
      <CheckCheck size={20} />
      {filter === "today" ? "今天没有到期的待办" : "没有匹配的待办"}
      {!compact && <span>在任意文档中输入 /待办，即可在此安排时间。</span>}
    </div>}
    {tasks.slice(0, compact ? 5 : undefined).map(task => {
      const { block, checked, dueAt, repeat } = task;
      const page = pages.get(block.page_id);
      return <div key={block.id} className="flex min-h-14 items-center gap-3 border-b border-[var(--cn-border)] py-2 last:border-b-0">
        <input type="checkbox" aria-label={"完成 " + block.plain_text} checked={checked}
          disabled={busy} onChange={() => void save(task)} className="h-4 w-4 shrink-0 accent-[var(--cn-accent)]" />
        <button type="button" className="min-w-0 flex-1 text-left" onClick={() => openPage({
          workspaceId, pageId: block.page_id, title: page?.title || "文档", icon: page?.icon, blockId: block.id,
        })}>
          <span className={`block truncate text-sm ${checked ? "text-[var(--cn-text-muted)] line-through" : ""}`}>{block.plain_text}</span>
          <span className="block truncate text-xs text-[var(--cn-text-muted)]">{page?.title ?? "查看原文"}</span>
        </button>
        <button type="button" title="设置截止时间、重复与提醒" aria-label={"安排 " + block.plain_text}
          onClick={() => setSchedule(task)}
          className={`flex shrink-0 items-center gap-1 rounded-md px-1.5 py-2 text-xs hover:bg-[var(--cn-bg-hover)] ${dueAt && !checked && dueAt < Date.now() ? "text-[var(--cn-danger)]" : "text-[var(--cn-text-muted)]"}`}>
          {repeat && <Repeat size={12} />}{task.remindMinutes !== null && <Bell size={12} />}
          {dueAt ? formatDateTime(dueAt).slice(5) : <CalendarClock size={15} />}
        </button>
      </div>;
    })}
    {schedule && <ScheduleForm task={schedule} onSave={v => void save(schedule, v)} close={() => setSchedule(null)} busy={busy} />}
  </div>;
}
