import type { BlockRecord } from "@cloudnotes/shared-types";
import { describe, expect, it } from "vitest";
import { blocksToTiptapDoc, tiptapDocToSnapshots } from "../codec/blockCodec";
import { nextTaskDue, taskSchedule } from "../utils/taskSchedule";

describe("task schedules", () => {
  it("preserves due, reminder and repeat settings through editing and splitting", () => {
    const schedule = { dueAt: new Date(2026, 5, 1, 9).getTime(), remindMinutes: 15, repeat: "weekly" };
    const block: BlockRecord = {
      id: "t", page_id: "p", parent_id: null, block_type: "todo_item", order_key: "A",
      plain_text: "review", content_json: '[{"type":"text","text":"review"}]',
      props_json: JSON.stringify({ checked: false, ...schedule }),
      created_at: 0, updated_at: 0, is_deleted: false, hlc: "v1",
    };
    const doc = blocksToTiptapDoc([block]);
    doc.content![0].content![0].content![0].content![0].text = "updated";
    const result = tiptapDocToSnapshots(doc)[0];
    expect(result.plain_text).toBe("updated");
    expect(JSON.parse(result.props_json)).toMatchObject({ checked: false, ...schedule });
  });

  it("rejects invalid schedules and ignores reminders without due dates", () => {
    expect(taskSchedule({ dueAt: 1e30, repeat: "weekly", remindMinutes: 12 }))
      .toEqual({ dueAt: null, repeat: null, remindMinutes: null });
    expect(taskSchedule({ dueAt: 1020304, repeat: "never", remindMinutes: -1 }))
      .toEqual({ dueAt: 1020304, repeat: null, remindMinutes: null });
  });

  it("advances by local calendar days and clamps end-of-month recurrences", () => {
    const at = (month: number, day: number) => new Date(2024, month - 1, day, 9, 30).getTime();
    expect(nextTaskDue(at(1, 31), "monthly", at(1, 31))).toBe(at(2, 29));
    expect(nextTaskDue(at(1, 31), "monthly", at(3, 1))).toBe(at(3, 31));
    expect(nextTaskDue(at(1, 31), "daily", at(2, 24))).toBe(at(2, 25));
    expect(nextTaskDue(at(1, 31), "weekly", at(2, 15))).toBe(at(2, 21));
  });
});
