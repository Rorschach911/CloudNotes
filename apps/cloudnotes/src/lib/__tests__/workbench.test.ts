import { describe, expect, it, vi } from "vitest";
import type { BlockRecord } from "@cloudnotes/shared-types";
import { localDate, taskList, updateTask } from "../workbench";
import { applyCheckedBlockMutations } from "../ipc";

vi.mock("../ipc", () => ({ applyCheckedBlockMutations: vi.fn(async () => ({ latest_hlc: "a2", updated_block_ids: ["a"] })) }));

function task(id: string, props: Record<string, unknown>): BlockRecord {
  return {
    id, page_id: "p", parent_id: null, block_type: "todo_item", order_key: id,
    plain_text: id, content_json: JSON.stringify([{ type: "text", text: id }]),
    props_json: JSON.stringify(props), created_at: 0, updated_at: 0, is_deleted: false, hlc: "a1",
  };
}

describe("workbench tasks", () => {
  it("filters on local calendar dates including overdue tasks", () => {
    const yesterday = new Date(2026,11,24,23,59);
    const today = new Date(2026,11,25,0,1);
    const tomorrow = new Date(2026,11,26);
    const blocks = [
      task("done", { dueAt: +today, checked: true }), task("tomorrow", { dueAt: +tomorrow }),
      task("today", { dueAt: +today }), task("overdue", { dueAt: +yesterday }),
      task("unscheduled", {}), task("", {}),
    ];
    expect(localDate(today, true)).toBe("2026-12-25T00:01");
    expect(taskList(blocks, "today", localDate(today)).map(t => t.block.id)).toEqual(["overdue", "today"]);
    expect(taskList(blocks, "done", localDate(today)).map(t => t.block.id)).toEqual(["done"]);
    expect(taskList(blocks, "open", localDate(today))).toHaveLength(4);
  });
  it("keeps the original block version, formatting and inline content when scheduling", async () => {
    const block = task("a", { textColor: "orange", checked: false });
    const schedule = { dueAt: Date.now(), remindMinutes: 15, repeat: "weekly" as const };
    const [selected] = taskList([block], "open", localDate());
    await updateTask("ws", selected, schedule);
    const request = vi.mocked(applyCheckedBlockMutations).mock.calls[0][0];
    expect(request.expected_hlcs).toEqual({ a: "a1" });
    expect(request.mutations[0]).toMatchObject({ id: "a", kind: "upsert_block", content_json: block.content_json });
    if (request.mutations[0].kind === "upsert_block") {
      expect(JSON.parse(request.mutations[0].props_json)).toEqual({ ...schedule, textColor: "orange", checked: false });
    }
  });
});
