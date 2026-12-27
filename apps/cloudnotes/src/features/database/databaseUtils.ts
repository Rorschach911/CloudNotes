import type {
  DatabaseFieldDef,
  DatabaseFieldType,
  DatabaseRowItem,
  DatabaseViewDef,
  DatabaseViewType,
} from "@cloudnotes/shared-types";

export interface SelectOption {
  id: string;
  label: string;
  color: string;
}

export interface FieldOptions {
  targetDatabaseId?: string;
  relationFieldId?: string;
  sourceFieldId?: string;
  rollup?: "count" | "sum" | "avg" | "min" | "max";
  formula?: string;
  automation?: { targetFieldId: string; checked: boolean; value: string };
  choices?: SelectOption[];
  options?: SelectOption[];
  format?: string;
}

export type FilterOperator =
  | "contains"
  | "not_contains"
  | "eq"
  | "neq"
  | "is_empty"
  | "not_empty"
  | "gt"
  | "lt"
  | "is_checked"
  | "is_unchecked";

export interface ViewFilterRule {
  id: string;
  fieldId: string;
  op: FilterOperator;
  value: string;
}

export interface ViewSortRule {
  fieldId: string;
  direction: "asc" | "desc";
}

export type AggregationType = "none" | "count" | "not_empty" | "empty" | "sum" | "avg" | "min" | "max";

export interface ViewConfig {
  filterMatch?: "and" | "or";
  filters?: ViewFilterRule[];
  sorts?: ViewSortRule[];
  groupByFieldId?: string | null;
  dateFieldId?: string | null;
  endDateFieldId?: string | null;
  hiddenFieldIds?: string[];
  aggregations?: Record<string, AggregationType>;
}

export const SELECT_COLORS: Array<{ key: string; label: string; bg: string; fg: string }> = [
  { key: "gray", label: "灰", bg: "rgba(120, 125, 135, 0.16)", fg: "var(--cn-text-secondary)" },
  { key: "blue", label: "蓝", bg: "rgba(59, 130, 246, 0.16)", fg: "#2563eb" },
  { key: "green", label: "绿", bg: "rgba(34, 197, 94, 0.16)", fg: "#16a34a" },
  { key: "yellow", label: "黄", bg: "rgba(234, 179, 8, 0.18)", fg: "#b45309" },
  { key: "orange", label: "橙", bg: "rgba(249, 115, 22, 0.16)", fg: "#ea580c" },
  { key: "red", label: "红", bg: "rgba(239, 68, 68, 0.16)", fg: "#dc2626" },
  { key: "purple", label: "紫", bg: "rgba(168, 85, 247, 0.16)", fg: "#7c3aed" },
  { key: "pink", label: "粉", bg: "rgba(236, 72, 153, 0.16)", fg: "#db2777" },
  { key: "teal", label: "青", bg: "rgba(20, 184, 166, 0.16)", fg: "#0d9488" },
];

export function getSelectColorStyle(colorKey: string) {
  return SELECT_COLORS.find((c) => c.key === colorKey) ?? SELECT_COLORS[0];
}

export const FIELD_TYPE_META: Record<DatabaseFieldType, { label: string; icon: string }> = {
  title: { label: "标题", icon: "Aa" },
  text: { label: "文本", icon: "¶" },
  number: { label: "数字", icon: "#" },
  select: { label: "单选", icon: "◉" },
  multi_select: { label: "多选", icon: "☰" },
  checkbox: { label: "复选框", icon: "☑" },
  date: { label: "日期", icon: "📅" },
  url: { label: "链接", icon: "🔗" },
  email: { label: "邮箱", icon: "✉" },
  phone: { label: "电话", icon: "☎" },
  created_time: { label: "创建时间", icon: "🕒" },
  updated_time: { label: "更新时间", icon: "↻" },
  auto_id: { label: "自动编号", icon: "ID" },
  relation: { label: "关联记录", icon: "⇄" },
  rollup: { label: "关联汇总", icon: "Σ" },
  formula: { label: "公式", icon: "ƒ" },
};

export const VIEW_TYPE_META: Record<DatabaseViewType, { label: string; icon: string }> = {
  table: { label: "表格", icon: "⊞" },
  board: { label: "看板", icon: "⫿" },
  calendar: { label: "日历", icon: "📅" },
  gallery: { label: "画廊", icon: "▦" },
  list: { label: "列表", icon: "≡" },
  timeline: { label: "时间轴", icon: "↦" },
};

export function parseFieldOptions(field: DatabaseFieldDef): FieldOptions {
  try {
    const parsed = JSON.parse(field.options_json || "{}");
    return typeof parsed === "object" && parsed !== null ? parsed : {};
  } catch {
    return {};
  }
}

export function parseSelectOptions(field: DatabaseFieldDef): SelectOption[] {
  const parsed = parseFieldOptions(field);
  const list = parsed.choices ?? parsed.options;
  return Array.isArray(list) ? list : [];
}

export function parseRowValues(row: DatabaseRowItem): Record<string, unknown> {
  try {
    const parsed = JSON.parse(row.values_json || "{}");
    return typeof parsed === "object" && parsed !== null ? parsed : {};
  } catch {
    return {};
  }
}

export function parseViewConfig(view: DatabaseViewDef | null): ViewConfig {
  if (!view) return {};
  try {
    const parsed = JSON.parse(view.config_json || "{}");
    return typeof parsed === "object" && parsed !== null ? parsed : {};
  } catch {
    return {};
  }
}

export function autoIdLabel(row: DatabaseRowItem, prefix: string) {
  const number = `${prefix || "REC"}-${row.auto_id}`;
  return row.auto_id_suffix ? number + "·" + row.auto_id_suffix : number;
}

export function getCellRawValue(
  row: DatabaseRowItem,
  field: DatabaseFieldDef,
  values?: Record<string, unknown>,
  autoIdPrefix = "REC",
): unknown {
  switch (field.field_type) {
    case "title":
      return row.title;
    case "created_time":
      return row.created_at;
    case "updated_time":
      return row.updated_at;
    case "auto_id":
      return autoIdLabel(row, autoIdPrefix);
    default: {
      const map = values ?? parseRowValues(row);
      return map[field.id];
    }
  }
}

function isEmptyValue(val: unknown): boolean {
  if (val === null || val === undefined) return true;
  if (typeof val === "string") return val.trim() === "";
  if (Array.isArray(val)) return val.length === 0;
  return false;
}

function evaluateRule(
  row: DatabaseRowItem,
  fieldsById: Map<string, DatabaseFieldDef>,
  rule: ViewFilterRule,
  autoIdPrefix: string,
): boolean {
  const field = fieldsById.get(rule.fieldId);
  if (!field) return true;
  const raw = getCellRawValue(row, field, undefined, autoIdPrefix);

  switch (rule.op) {
    case "is_empty":
      return isEmptyValue(raw);
    case "not_empty":
      return !isEmptyValue(raw);
    case "is_checked":
      return Boolean(raw) === true;
    case "is_unchecked":
      return Boolean(raw) === false;
    case "eq": {
      if (Array.isArray(raw)) return raw.map(String).includes(rule.value);
      return String(raw ?? "").toLowerCase() === rule.value.toLowerCase();
    }
    case "neq": {
      if (Array.isArray(raw)) return !raw.map(String).includes(rule.value);
      return String(raw ?? "").toLowerCase() !== rule.value.toLowerCase();
    }
    case "contains": {
      const text = Array.isArray(raw) ? raw.join(" ") : String(raw ?? "");
      return text.toLowerCase().includes(rule.value.toLowerCase());
    }
    case "not_contains": {
      const text = Array.isArray(raw) ? raw.join(" ") : String(raw ?? "");
      return !text.toLowerCase().includes(rule.value.toLowerCase());
    }
    case "gt": {
      const a = Number(raw);
      const b = Number(rule.value);
      return !Number.isNaN(a) && !Number.isNaN(b) && a > b;
    }
    case "lt": {
      const a = Number(raw);
      const b = Number(rule.value);
      return !Number.isNaN(a) && !Number.isNaN(b) && a < b;
    }
    default:
      return true;
  }
}

export function applyFiltersAndSorts(
  rows: DatabaseRowItem[],
  fields: DatabaseFieldDef[],
  config: ViewConfig,
  searchQuery: string,
  autoIdPrefix = "REC",
): DatabaseRowItem[] {
  const fieldsById = new Map(fields.map((f) => [f.id, f]));
  const q = searchQuery.trim().toLowerCase();
  const rules = config.filters ?? [];
  const matchAll = (config.filterMatch ?? "and") === "and";

  let result = rows.filter((row) => {
    if (q) {
      const vals = parseRowValues(row);
      const hay = [
        row.title,
        row.icon ?? "",
        autoIdLabel(row, autoIdPrefix),
        ...Object.values(vals).map((v) => (Array.isArray(v) ? v.join(" ") : String(v ?? ""))),
      ]
        .join(" ")
        .toLowerCase();
      if (!hay.includes(q)) return false;
    }

    if (rules.length > 0) {
      if (matchAll) {
        for (const rule of rules) {
          if (!evaluateRule(row, fieldsById, rule, autoIdPrefix)) return false;
        }
      } else {
        const anyHit = rules.some((rule) => evaluateRule(row, fieldsById, rule, autoIdPrefix));
        if (!anyHit) return false;
      }
    }
    return true;
  });

  const sorts = config.sorts ?? [];
  if (sorts.length > 0) {
    result = [...result].sort((a, b) => {
      for (const s of sorts) {
        const field = fieldsById.get(s.fieldId);
        if (!field) continue;
        const va = getCellRawValue(a, field, undefined, autoIdPrefix);
        const vb = getCellRawValue(b, field, undefined, autoIdPrefix);
        let cmp = 0;
        if (["number", "formula", "rollup", "created_time", "updated_time"].includes(field.field_type)) {
          const na = Number(va ?? 0);
          const nb = Number(vb ?? 0);
          cmp = (Number.isFinite(na) ? na : 0) - (Number.isFinite(nb) ? nb : 0);
        } else if (field.field_type === "checkbox") {
          cmp = Number(Boolean(va)) - Number(Boolean(vb));
        } else {
          cmp = String(va ?? "").localeCompare(String(vb ?? ""), "zh-CN");
        }
        if (cmp !== 0) return s.direction === "desc" ? -cmp : cmp;
      }
      return a.order_key.localeCompare(b.order_key);
    });
  }

  return result;
}

export function computeColumnAggregation(
  rows: DatabaseRowItem[],
  field: DatabaseFieldDef,
  agg: AggregationType,
): string {
  if (agg === "none") return "";
  if (agg === "count") return `计数 ${rows.length}`;

  const vals = rows.map((r) => getCellRawValue(r, field));
  if (agg === "not_empty") {
    const n = vals.filter((v) => !isEmptyValue(v)).length;
    return `非空 ${n}`;
  }
  if (agg === "empty") {
    const n = vals.filter((v) => isEmptyValue(v)).length;
    return `为空 ${n}`;
  }

  const nums = vals
    .map((v) => (typeof v === "number" ? v : Number(v)))
    .filter((n) => !Number.isNaN(n) && Number.isFinite(n));
  if (nums.length === 0) return "-";

  if (agg === "sum") {
    const sum = nums.reduce((a, b) => a + b, 0);
    return `求和 ${Number(sum.toFixed(2))}`;
  }
  if (agg === "avg") {
    const avg = nums.reduce((a, b) => a + b, 0) / nums.length;
    return `均值 ${Number(avg.toFixed(2))}`;
  }
  if (agg === "min") return `最小 ${Math.min(...nums)}`;
  if (agg === "max") return `最大 ${Math.max(...nums)}`;
  return "";
}

export function formatShortTimestamp(ms: number): string {
  if (!ms) return "";
  try {
    const d = new Date(ms);
    const pad = (n: number) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
  } catch {
    return "";
  }
}
