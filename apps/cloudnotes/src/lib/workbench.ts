import { nextTaskDue, taskSchedule, type EditorShortcuts, type TaskSchedule } from "@cloudnotes/editor";
import type { BlockRecord, PageMeta } from "@cloudnotes/shared-types";
import { applyCheckedBlockMutations, safeInvoke } from "@/lib/ipc";
import { emitPageBlocksSynced, flushAllEditors } from "@/lib/editorRegistry";

export interface Preferences {
  daily: boolean;
  weekly: boolean;
  shortcuts: EditorShortcuts;
}

export interface Overview {
  tasks: BlockRecord[];
  recent: string[];
  preferences: Preferences;
}

export const templates = {
  daily: ["📔", "日记", "今日计划、随手记与收获"],
  weekly: ["📅", "周报", "本周进展、问题与下周计划"],
  meeting: ["💬", "会议纪要", "参会人、结论与跟进事项"],
  project: ["📐", "项目计划", "验收条件、里程碑与风险"],
} as const;

export const getOverview = (workspaceId: string) =>
  safeInvoke<Overview>("workspace_overview", { workspaceId });
export const recordVisit = (workspaceId: string, pageId: string) =>
  safeInvoke<void>("record_page_visit", { workspaceId, pageId });
export const updatePreferences = (workspaceId: string, prefs: Preferences) =>
  safeInvoke<void>("update_workbench_preferences", { workspaceId, prefs });
export const createTemplateNote = (workspaceId: string, template: keyof typeof templates, automatic = false) =>
  safeInvoke<PageMeta | null>("create_template_note", { workspaceId, template, date: localDate(), automatic });

export function localDate(date = new Date(), includeTime = false) {
  const pad = (n: number) => String(n).padStart(2, "0");
  const day = [date.getFullYear(), pad(date.getMonth() + 1), pad(date.getDate())].join("-");
  return includeTime ? day + "T" + pad(date.getHours()) + ":" + pad(date.getMinutes()) : day;
}

export function readTask(block: BlockRecord) {
  let props: Record<string, unknown>;
  try {
    props = JSON.parse(block.props_json);
    if (!props || typeof props !== "object" || Array.isArray(props)) return null;
  } catch {
    return null;
  }
  return { block, checked: Boolean(props.checked), ...taskSchedule(props) };
}

export type Task = NonNullable<ReturnType<typeof readTask>>;
export type TaskFilter = "today" | "open" | "done" | "all";

export function taskList(blocks: BlockRecord[], filter: TaskFilter, today: string) {
  return blocks.map(readTask)
    .filter((t): t is Task => t !== null && (!!t.block.plain_text.trim() || Boolean(t.dueAt)))
    .filter(t => {
      if (filter === "all") return true;
      if (filter === "done") return t.checked;
      if (filter === "open") return !t.checked;
      return !t.checked && t.dueAt !== null && localDate(new Date(t.dueAt)) <= today;
    }).sort((a,b) => Number(a.checked) - Number(b.checked) || (a.dueAt ?? Infinity) - (b.dueAt ?? Infinity));
}

export async function updateTask(workspaceId: string, task: Task, schedule?: TaskSchedule) {
  const { block, checked, dueAt, repeat } = task;
  await flushAllEditors(true);
  const change = schedule ?? (!checked && dueAt && repeat
    ? { checked: false, dueAt: nextTaskDue(dueAt, repeat) }
    : { checked: !checked });
  const res = await applyCheckedBlockMutations({
    workspace_id: workspaceId, page_id: block.page_id,
    expected_hlcs: { [block.id]: block.hlc },
    mutations: [{
      kind: "upsert_block", id: block.id, block_type: "todo_item", order_key: block.order_key,
      parent_id: block.parent_id, plain_text: block.plain_text, content_json: block.content_json,
      props_json: JSON.stringify({ ...JSON.parse(block.props_json), ...change }),
    }],
  });
  emitPageBlocksSynced({
    workspace_id: workspaceId, page_id: block.page_id, hlc: res.latest_hlc,
    source: "task", updated_block_ids: res.updated_block_ids,
  });
}
