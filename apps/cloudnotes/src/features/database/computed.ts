import type { DatabaseFieldDef, DatabaseFullData, DatabaseRowItem } from "@cloudnotes/shared-types";
import { parseFieldOptions, parseRowValues, type FieldOptions } from "./databaseUtils";

export type RelatedTables = ReadonlyMap<string, DatabaseFullData>;
const numeric = ["number", "checkbox", "rollup"];
export const operandFields = (fields: DatabaseFieldDef[]) => fields.filter((f) => numeric.includes(f.field_type));

// Arithmetic only. Each field is bound to a stable id when the expression is saved.
export function bindFormula(source: string, fields: DatabaseFieldDef[]): string {
  const operands = operandFields(fields);
  const bound = source.replace(/\[([^\]]+)\]/g, (_, name: string) => {
    const found = operands.filter((f) => f.name === name);
    if (found.length !== 1) throw new Error("请使用唯一的数值、复选框或汇总字段名。");
    return "[" + found[0].id + "]";
  });
  calculate(bound, () => 1, true);
  return bound;
}

export function calculate(expression: string, lookup: (id: string) => number, validate = false) {
  if (typeof expression !== "string" || expression.length > 1024) throw new Error("公式过长");
  const tokens = expression.match(/\[[a-zA-Z0-9_-]+\]|\d+(?:\.\d+)?|\.\d+|\S/g) ?? [];
  if (tokens.length > 128) throw new Error("公式过长");
  let cursor = 0;
  function atom(): number {
    const token = tokens[cursor++];
    if (token === "-") return -atom();
    if (token === "+") return atom();
    if (token === "(") {
      const value = sum();
      if (tokens[cursor++] !== ")") throw new Error("缺少右括号");
      return value;
    }
    if (token?.startsWith("[") && token.endsWith("]")) return lookup(token.slice(1, -1));
    if (token && Number.isFinite(Number(token))) return Number(token);
    throw new Error("请使用数字、[字段名]、括号和四则运算符");
  }
  function product(): number {
    let value = atom();
    while (tokens[cursor] === "*" || tokens[cursor] === "/") {
      const op = tokens[cursor++];
      const next = atom();
      if (!validate && op === "/" && next === 0) throw new Error("除数为零");
      value = op === "*" ? value * next : value / next;
    }
    return value;
  }
  function sum(): number {
    let value = product();
    while (tokens[cursor] === "+" || tokens[cursor] === "-") {
      const op = tokens[cursor++];
      const next = product();
      value = op === "+" ? value + next : value - next;
    }
    return value;
  }
  const answer = sum();
  if (cursor !== tokens.length || (!validate && !Number.isFinite(answer))) throw new Error("公式无效");
  return answer;
}

function summarize(values: Record<string, unknown>, opts: FieldOptions,
  fields: Map<string, DatabaseFieldDef>, tables: RelatedTables,
  indices: Map<DatabaseFullData, Map<string, DatabaseRowItem>>) {
  const relation = fields.get(opts.relationFieldId ?? "");
  if (!relation || relation.field_type !== "relation") return "#关联失效";
  const target = tables.get(parseFieldOptions(relation).targetDatabaseId ?? "");
  if (!target) return "#关联表不可用";
  const selected = values[relation.id];
  const ids = new Set(Array.isArray(selected) ? selected : []);
  let index = indices.get(target);
  if (!index) {
    index = new Map(target.rows.map((row) => [row.id, row]));
    indices.set(target, index);
  }
  const rows: DatabaseRowItem[] = [];
  for (const id of ids) {
    const row = index.get(id);
    if (row) rows.push(row);
  }
  if (opts.rollup === "count") return rows.length;
  const source = target.fields.find((f) => f.id === opts.sourceFieldId && f.field_type === "number");
  if (!source) return "#汇总字段失效";
  const nums = rows.map((r) => parseRowValues(r)[source.id])
    .filter((v) => v != null && v !== "").map(Number).filter(Number.isFinite);
  if (!nums.length) return opts.rollup === "sum" ? 0 : null;
  const total = nums.reduce((a, b) => a + b, 0);
  switch (opts.rollup) {
    case "sum": return total;
    case "avg": return total / nums.length;
    case "max": return nums.reduce((a, b) => Math.max(a, b));
    case "min": return nums.reduce((a, b) => Math.min(a, b));
    default: return "#汇总方式无效";
  }
}

// Read-only projection used by table/list/cards, search, sorting and filters.
// Mutations use the raw source row and never serialize derived results.
export function projectRows(rows: DatabaseRowItem[], fields: DatabaseFieldDef[], tables: RelatedTables) {
  const computed = fields.filter((f) => f.field_type === "formula" || f.field_type === "rollup");
  if (!computed.length) return rows;
  const byId = new Map(fields.map((f) => [f.id, f]));
  const indices = new Map<DatabaseFullData, Map<string, DatabaseRowItem>>();
  const rollups = computed.filter((f) => f.field_type === "rollup")
    .map((field) => ({ id: field.id, options: parseFieldOptions(field) }));
  const formulas = computed.filter((f) => f.field_type === "formula")
    .map((field) => ({ id: field.id, expression: parseFieldOptions(field).formula ?? "" }));
  return rows.map((row) => {
    const values = parseRowValues(row);
    for (const field of rollups) values[field.id] = summarize(values, field.options, byId, tables, indices);
    for (const field of formulas) {
      try {
        values[field.id] = calculate(field.expression, (id) => {
          if (!numeric.includes(byId.get(id)?.field_type ?? "")) throw new Error("引用字段不存在");
          const value = Number(values[id] ?? 0);
          if (!Number.isFinite(value)) throw new Error("字段不是数字");
          return value;
        });
      } catch (cause) {
        values[field.id] = "#" + (cause instanceof Error ? cause.message : "公式错误");
      }
    }
    return { ...row, values_json: JSON.stringify(values) };
  });
}

export function cellPatch(row: DatabaseRowItem, fieldId: string, value: unknown) {
  const raw = parseRowValues(row);
  return {
    changed_field_id: fieldId,
    expected_value_json: JSON.stringify(raw[fieldId] ?? null),
    values_json: JSON.stringify({ ...raw, [fieldId]: value }),
  };
}

// UTC day numbers avoid off-by-one errors around daylight saving changes.
export function timelineRange(start: unknown, finish: unknown, year: number, month: number) {
  const day = 86_400_000;
  const parse = (value: unknown) => {
    if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return NaN;
    const ms = Date.parse(value + "T00:00:00Z");
    return Number.isFinite(ms) && new Date(ms).toISOString().slice(0, 10) === value ? ms / day : NaN;
  };
  const a = parse(start), b = finish ? parse(finish) : a;
  const first = Date.UTC(year, month, 1) / day;
  const last = Date.UTC(year, month + 1, 1) / day - 1;
  if (!Number.isFinite(a) || !Number.isFinite(b) || b < a || a > last || b < first) return null;
  return { offset: Math.max(0, a - first), span: Math.min(last, b) - Math.max(first, a) + 1 };
}
