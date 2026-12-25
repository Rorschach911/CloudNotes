import type { DatabaseFieldDef, DatabaseRowItem } from "@cloudnotes/shared-types";
import { searchEmojis } from "@cloudnotes/ui";
import { describe, expect, it } from "vitest";
import {
  applyFiltersAndSorts,
  computeColumnAggregation,
  type ViewConfig,
} from "../databaseUtils";

const SAMPLE_FIELDS: DatabaseFieldDef[] = [
  {
    id: "f_title",
    database_id: "db1",
    name: "名称",
    field_type: "title",
    order_key: "a0",
    options_json: "{}",
    width: 240,
    is_visible: true,
    is_primary: true,
  },
  {
    id: "f_status",
    database_id: "db1",
    name: "状态",
    field_type: "select",
    order_key: "a1",
    options_json: JSON.stringify({
      options: [
        { id: "todo", label: "待办", color: "gray" },
        { id: "done", label: "已完成", color: "green" },
      ],
    }),
    width: 120,
    is_visible: true,
    is_primary: false,
  },
  {
    id: "f_score",
    database_id: "db1",
    name: "分数",
    field_type: "number",
    order_key: "a2",
    options_json: "{}",
    width: 100,
    is_visible: true,
    is_primary: false,
  },
];

const SAMPLE_ROWS: DatabaseRowItem[] = [
  {
    id: "r1",
    database_id: "db1",
    page_id: "p1",
    order_key: "a0",
    auto_id: 1,
    title: "🚀 发布版本",
    icon: "🚀",
    cover_json: null,
    values_json: JSON.stringify({ f_status: "done", f_score: 95 }),
    created_at: 1000,
    updated_at: 1000,
    hlc: "1",
  },
  {
    id: "r2",
    database_id: "db1",
    page_id: "p2",
    order_key: "a1",
    auto_id: 2,
    title: "📝 编写文档",
    icon: "📝",
    cover_json: null,
    values_json: JSON.stringify({ f_status: "todo", f_score: 60 }),
    created_at: 2000,
    updated_at: 2000,
    hlc: "2",
  },
  {
    id: "r3",
    database_id: "db1",
    page_id: "p3",
    order_key: "a2",
    auto_id: 3,
    title: "🔥 修复缺陷",
    icon: "🔥",
    cover_json: null,
    values_json: JSON.stringify({ f_status: "done", f_score: 85 }),
    created_at: 3000,
    updated_at: 3000,
    hlc: "3",
  },
];

describe("Multi-View Database utilities & Emoji search", () => {
  it("filters rows with AND/OR rules and sorts numerically", () => {
    const cfgAnd: ViewConfig = {
      filterMatch: "and",
      filters: [
        { id: "1", fieldId: "f_status", op: "eq", value: "done" },
        { id: "2", fieldId: "f_score", op: "gt", value: "80" },
      ],
      sorts: [{ fieldId: "f_score", direction: "asc" }],
    };
    const res = applyFiltersAndSorts(SAMPLE_ROWS, SAMPLE_FIELDS, cfgAnd, "");
    expect(res.map((r) => r.id)).toEqual(["r3", "r1"]);

    const cfgOr: ViewConfig = {
      filterMatch: "or",
      filters: [
        { id: "1", fieldId: "f_status", op: "eq", value: "todo" },
        { id: "2", fieldId: "f_score", op: "gt", value: "90" },
      ],
      sorts: [{ fieldId: "f_score", direction: "desc" }],
    };
    const resOr = applyFiltersAndSorts(SAMPLE_ROWS, SAMPLE_FIELDS, cfgOr, "");
    expect(resOr.map((r) => r.id)).toEqual(["r1", "r2"]);
  });

  it("computes column aggregations accurately", () => {
    const scoreField = SAMPLE_FIELDS[2];
    expect(computeColumnAggregation(SAMPLE_ROWS, scoreField, "count")).toBe("计数 3");
    expect(computeColumnAggregation(SAMPLE_ROWS, scoreField, "sum")).toBe("求和 240");
    expect(computeColumnAggregation(SAMPLE_ROWS, scoreField, "avg")).toBe("均值 80");
    expect(computeColumnAggregation(SAMPLE_ROWS, scoreField, "min")).toBe("最小 60");
    expect(computeColumnAggregation(SAMPLE_ROWS, scoreField, "max")).toBe("最大 95");
  });

  it("searches emojis by Chinese, Pinyin, and English keywords", () => {
    expect(searchEmojis("火箭")[0]?.emoji).toBe("🚀");
    expect(searchEmojis("huojian")[0]?.emoji).toBe("🚀");
    expect(searchEmojis("rocket")[0]?.emoji).toBe("🚀");
    expect(searchEmojis("huo").some((e) => e.emoji === "🔥")).toBe(true);
    expect(searchEmojis("mcp").some((e) => e.emoji === "🔌" || e.emoji === "🤖")).toBe(true);
  });
});
