import { useMemo, useState } from "react";
import type { DatabaseFieldDef, DatabaseFullData, DatabaseRowItem } from "@cloudnotes/shared-types";
import { Button } from "@cloudnotes/ui";
import type { RelatedTables } from "./computed";
import { parseFieldOptions, parseSelectOptions } from "./databaseUtils";

type Candidate = [string, unknown];
type CellData = Pick<DatabaseFullData, "rows" | "fields">;
interface Conflict {
  row: DatabaseRowItem;
  field: DatabaseFieldDef;
  versions: Candidate[];
}

export function cellConflicts(data: CellData): Conflict[] {
  const fields = new Map(data.fields.map((f) => [f.id, f]));
  const result: Conflict[] = [];
  for (const row of data.rows) {
    if (!row.cell_conflicts_json) continue;
    const conflicts: Record<string, Record<string, unknown>> = JSON.parse(row.cell_conflicts_json);
    for (const [id, candidates] of Object.entries(conflicts)) {
      const field = fields.get(id);
      if (!field) continue;
      // The storage layer projects the greatest HLC until a user decides.
      const versions = Object.entries(candidates).sort(([a], [b]) => a < b ? 1 : a === b ? 0 : -1);
      if (versions.length > 1) result.push({ row, field, versions });
    }
  }
  return result;
}

function label(field: DatabaseFieldDef, value: unknown, tables: RelatedTables): string {
  if (value == null || value === "" || (Array.isArray(value) && !value.length)) return "（空）";
  if (typeof value === "boolean") return value ? "已勾选" : "未勾选";
  const choices = parseSelectOptions(field);
  const rows = tables.get(parseFieldOptions(field).targetDatabaseId ?? "")?.rows;
  return (Array.isArray(value) ? value : [value]).map((v) =>
    choices.find((choice) => choice.id === v)?.label ?? rows?.find((r) => r.id === v)?.title
      ?? (typeof v === "object" ? JSON.stringify(v) : String(v))
  ).join("、");
}

type Resolve = (row: DatabaseRowItem, fieldId: string, next: unknown, versions: string[]) => Promise<boolean>;

function Compare({ conflict: { row, field, versions }, tables, resolve }: {
  conflict: Conflict; tables: RelatedTables; resolve: Resolve;
}) {
  const [selected, setSelected] = useState<string>();
  const [saving, setSaving] = useState(false);
  const commit = async () => {
    const match = versions.find(([stamp]) => stamp === selected);
    if (!match || saving) return;
    setSaving(true);
    try {
      await resolve(row, field.id, match[1], versions.map(([stamp]) => stamp));
    } finally {
      setSaving(false);
    }
  };

  return (
    <fieldset className="space-y-2 border-t border-[var(--cn-border)] py-3" disabled={saving}>
      <legend className="break-all font-medium">{row.title || "无标题记录"} · {field.name}</legend>
      <div className="grid gap-2 sm:grid-cols-2">
        {versions.map(([stamp, value], i) => {
          const [time, , device] = stamp.split("-");
          return (
            <label key={stamp} className="flex cursor-pointer items-start gap-2 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-2">
              <input type="radio" className="mt-1" checked={stamp === selected} onChange={() => setSelected(stamp)} />
              <span className="min-w-0">
                <span className="text-[var(--cn-text-muted)]">
                  {i === 0 && "当前显示 · "}{device} · {new Date(parseInt(time, 16)).toLocaleString()}
                </span>
                <span className="mt-1 block whitespace-pre-wrap break-all">{label(field, value, tables)}</span>
              </span>
            </label>
          );
        })}
      </div>
      <Button size="sm" variant="secondary" disabled={!selected} loading={saving} onClick={() => void commit()}>
        保留选中的版本
      </Button>
    </fieldset>
  );
}

export function CellConflicts({ data, tables, resolve }: {
  data: CellData; tables: RelatedTables; resolve: Resolve;
}) {
  const conflicts = useMemo(() => cellConflicts(data), [data.fields, data.rows]);
  if (!conflicts.length) return null;
  return (
    <details className="my-2 rounded-lg border border-[var(--cn-warning)] bg-[var(--cn-warning-soft)] p-3 text-xs print:hidden">
      <summary className="cursor-pointer font-medium">有 {conflicts.length} 个单元格被多台设备同时修改，展开对比版本</summary>
      <p className="my-2 text-[var(--cn-text-secondary)]">请选择要保留的值。确认后，其他版本将从此列表移除，处理结果会在下次同步时传到其他设备。</p>
      {conflicts.map((conflict) => (
        <Compare key={JSON.stringify([conflict.row.id, conflict.field.id, conflict.versions.map(([v]) => v)])}
          conflict={conflict} tables={tables} resolve={resolve} />
      ))}
    </details>
  );
}
