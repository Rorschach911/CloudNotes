import type { DatabaseFieldDef, DatabaseFullData, DatabaseRowItem } from "@cloudnotes/shared-types";
import { describe, expect, it } from "vitest";
import { bindFormula, calculate, cellPatch, projectRows, timelineRange } from "../computed";
import { applyFiltersAndSorts, autoIdLabel, parseRowValues } from "../databaseUtils";
import { cellConflicts } from "../CellConflicts";

function field(id: string, field_type: DatabaseFieldDef["field_type"], options = {}): DatabaseFieldDef {
  return { id, name: id, field_type, database_id: "table", options_json: JSON.stringify(options),
    order_key: id, is_visible: true, is_primary: false, width: 120 };
}

function row(id: string, values: Record<string, unknown>): DatabaseRowItem {
  return { id, order_key: id, database_id: "table", values_json: JSON.stringify(values),
    title: id, auto_id: 1, icon: null, cover_json: null, page_id: id, created_at: 0, updated_at: 0, hlc: "v1" };
}

describe("多维表计算字段", () => {
  it("retains the published number and searches the suffix of duplicate allocations", () => {
    const first = { ...row("a", {}), auto_id_suffix: "8T7N4K" };
    const second = { ...row("b", {}), auto_id_suffix: "P9Q561" };
    expect(autoIdLabel(row("one", {}), "TASK")).toBe("TASK-1");
    expect(autoIdLabel(first, "TASK")).toBe("TASK-1·8T7N4K");
    expect(applyFiltersAndSorts([first, second], [], {}, "P9Q561", "TASK")).toEqual([second]);
  });

  it("compares concurrent versions in HLC order without dropping an empty candidate", () => {
    const item = row("r1", { amount: 22 });
    item.cell_conflicts_json = JSON.stringify({
      amount: { "001-0000-mobile": 11, "002-0000-desktop": 22, "001-0000-tablet": null },
    });
    const data = { fields: [field("amount", "number")], rows: [item] } as DatabaseFullData;
    const [conflict] = cellConflicts(data);
    expect(conflict.versions.map(([, value]) => value)).toEqual([22, null, 11]);
    expect(conflict.field.id).toBe("amount");
    const patch = cellPatch(conflict.row, conflict.field.id, conflict.versions[1][1]);
    expect(JSON.parse(patch.values_json)).toEqual({ amount: null });
    expect(patch.expected_value_json).toBe("22");
    expect(cellConflicts({ ...data, rows: [row("r1", { amount: 22 })] })).toEqual([]);
  });

  it("binds names to ids and parses only bounded arithmetic", () => {
    const expression = bindFormula("([价格] + 2) * -3 / 2", [{ ...field("price", "number"), name: "价格" }]);
    expect(expression).toBe("([price] + 2) * -3 / 2");
    expect(calculate(expression, () => 10)).toBe(-18);
    expect(calculate("1 + 6 / 3 * 2", () => 0)).toBe(5);
    for (const invalid of ["alert(1)", "window.x", "2**3", "1 / 0", "1+()", "(".repeat(130), "1 2", "1;2"]) {
      expect(() => calculate(invalid, () => 0)).toThrow();
    }
    expect(() => bindFormula("[不存在]", [])).toThrow();
  });

  it("rolls up linked rows and filters computed values without storing the projection", () => {
    const target = {
      fields: [field("price", "number")],
      rows: [row("a", { price: 2 }), row("b", { price: 5 }), row("c", { price: 7 })],
    } as DatabaseFullData;
    const fields = [
      field("links", "relation", { targetDatabaseId: "products" }),
      field("total", "rollup", { relationFieldId: "links", sourceFieldId: "price", rollup: "sum" }),
      field("double", "formula", { formula: "[total] * 2" }),
    ];
    const lines = [row("x", { links: ["a", "b", "a", "removed"] }), row("y", { links: ["a"] })];
    const projected = projectRows(lines, fields, new Map([["products", target]]));
    expect(parseRowValues(projected[0])).toMatchObject({ total: 7, double: 14 });
    expect(applyFiltersAndSorts(projected, fields, {
      filters: [{ id: "filter", fieldId: "double", op: "gt", value: "10" }],
    }, "")).toEqual([projected[0]]);
    const edit = cellPatch(lines[0], "links", []);
    expect(JSON.parse(edit.values_json)).toEqual({ links: [] });
    expect(JSON.parse(edit.expected_value_json)).toEqual(["a", "b", "a", "removed"]);
    expect(parseRowValues(projectRows(lines, fields, new Map())[0]).total).toBe("#关联表不可用");
  });

  it("clips date ranges to the visible month across leap years and rejects invalid dates", () => {
    expect(timelineRange("2024-01-28", "2024-02-03", 2024, 1)).toEqual({ offset: 0, span: 3 });
    expect(timelineRange("2024-02-28", "2024-03-02", 2024, 1)).toEqual({ offset: 27, span: 2 });
    expect(timelineRange("2025-02-29", undefined, 2025, 1)).toBeNull();
    expect(timelineRange("2024-02-06", "2024-02-05", 2024, 1)).toBeNull();
    expect(timelineRange("2024-03-01", undefined, 2024, 1)).toBeNull();
  });
});
