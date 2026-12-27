import type { DatabaseFieldDef, RowDatabaseContext } from "@cloudnotes/shared-types";
import { useToast } from "@cloudnotes/ui";
import { Database, ChevronRight } from "lucide-react";
import React, { useCallback, useState } from "react";
import {
  formatAppError,
  getRowDatabaseContext,
  updateDatabaseField,
  updateDatabaseRow,
} from "@/lib/ipc";
import { DatabaseCell } from "./DatabaseCell";
import { CellConflicts } from "./CellConflicts";
import { useDatabaseRefresh } from "./refresh";
import { useRelatedTables } from "./AdvancedFields";
import { cellPatch, projectRows } from "./computed";
import {
  FIELD_TYPE_META,
  parseFieldOptions,
  parseRowValues,
  type SelectOption,
} from "./databaseUtils";

export interface RowPropertiesHeaderProps {
  workspaceId: string;
  pageId: string;
  onNavigateDatabasePage?: (pageId: string, title: string, icon: string | null) => void;
  onRowTitleChanged?: (title: string, icon: string | null) => void;
}

export function RowPropertiesHeader(props: RowPropertiesHeaderProps) {
  return <RowProperties key={JSON.stringify([props.workspaceId, props.pageId])} {...props} />;
}

function RowProperties({
  workspaceId,
  pageId,
  onNavigateDatabasePage,
  onRowTitleChanged,
}: RowPropertiesHeaderProps) {
  const { pushToast } = useToast();
  const [ctx, setCtx] = useState<RowDatabaseContext | null>(null);
  const load = useCallback(async (silent: boolean, current: () => boolean) => {
    try {
      const result = await getRowDatabaseContext(workspaceId, pageId);
      if (current()) setCtx(result);
    } catch {
      if (!silent && current()) setCtx(null);
    }
  }, [workspaceId, pageId]);
  const refresh = useDatabaseRefresh(workspaceId, load);

  const tables = useRelatedTables(workspaceId, ctx?.fields);
  if (!ctx || ctx.row.page_id !== pageId) return null;

  const nonTitleFields = ctx.fields.filter((f) => f.field_type !== "title");
  const values = parseRowValues(projectRows([ctx.row], ctx.fields, tables)[0]);

  const handleUpdateCell = async (fieldId: string, nextVal: unknown, versions?: string[]) => {
    try {
      const updated = await refresh.write(updateDatabaseRow({
        workspace_id: workspaceId,
        database_id: ctx.database.id,
        row_id: ctx.row.id,
        ...cellPatch(ctx.row, fieldId, nextVal),
        resolve_cell_hlcs: versions,
      }));
      setCtx((prev) => (prev?.row.id === updated.id && prev.row.hlc < updated.hlc ? { ...prev, row: updated } : prev));
      onRowTitleChanged?.(updated.title, updated.icon);
      return true;
    } catch (err) {
      pushToast({ title: "更新属性失败", description: formatAppError(err), variant: "error" });
      refresh.refresh();
      return false;
    }
  };

  const handleAddSelectOption = async (field: DatabaseFieldDef, newOption: SelectOption) => {
    const opts = parseFieldOptions(field);
    const existing = opts.choices ?? opts.options ?? [];
    const nextOpts = { ...opts, choices: [...existing, newOption] };
    try {
      const updatedField = await updateDatabaseField({
        workspace_id: workspaceId,
        database_id: ctx.database.id,
        field_id: field.id,
        options_json: JSON.stringify(nextOpts),
      });
      setCtx((prev) =>
        prev
          ? {
              ...prev,
              fields: prev.fields.map((f) => (f.id === updatedField.id ? updatedField : f)),
            }
          : prev,
      );
    } catch (err) {
      pushToast({ title: "新增选项失败", description: formatAppError(err), variant: "error" });
    }
  };

  return (
    <div {...refresh.events} className="mb-5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-3.5">
      <div className="mb-2.5 flex items-center gap-1.5 text-xs text-[var(--cn-text-muted)]">
        <Database size={13} className="text-[var(--cn-accent)]" />
        <span>所属多维表</span>
        <ChevronRight size={12} />
        {ctx.database.page_id && onNavigateDatabasePage ? (
          <button
            type="button"
            onClick={() =>
              onNavigateDatabasePage(
                ctx.database.page_id as string,
                ctx.database.title,
                ctx.database.icon,
              )
            }
            className="inline-flex items-center gap-1 font-medium text-[var(--cn-accent)] hover:underline"
          >
            <span>{ctx.database.icon || "🗂️"}</span>
            <span>{ctx.database.title}</span>
          </button>
        ) : (
          <span className="font-medium text-[var(--cn-text-primary)]">
            {ctx.database.icon || "🗂️"} {ctx.database.title}
          </span>
        )}
      </div>

      <CellConflicts data={{ fields: ctx.fields, rows: [ctx.row] }} tables={tables}
        resolve={(_, field, value, versions) => handleUpdateCell(field, value, versions)} />

      <div className="grid grid-cols-1 gap-y-1.5 sm:grid-cols-2 sm:gap-x-6">
        {nonTitleFields.map((field) => (
          <div key={field.id} className="flex items-center gap-2 text-xs">
            <div className="flex w-24 shrink-0 items-center gap-1.5 truncate text-[var(--cn-text-muted)]">
              <span className="text-[11px] opacity-75">
                {FIELD_TYPE_META[field.field_type]?.icon}
              </span>
              <span className="truncate">{field.name}</span>
            </div>
            <div className="min-w-0 flex-1">
              <DatabaseCell
                tables={tables}
                row={ctx.row}
                field={field}
                value={values[field.id]}
                autoIdPrefix={ctx.database.auto_id_prefix}
                onChangeValue={(val) => handleUpdateCell(field.id, val)}
                onAddSelectOption={handleAddSelectOption}
              />
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
