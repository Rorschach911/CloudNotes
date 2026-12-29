import type { DatabaseFieldDef, DatabaseRowItem } from "@cloudnotes/shared-types";
import { EmojiPicker, Popover } from "@cloudnotes/ui";
import { Check, ExternalLink, FileText, Plus } from "lucide-react";
import React, { useRef, useState } from "react";
import { RelationCell } from "./AdvancedFields";
import type { RelatedTables } from "./computed";
import {
  autoIdLabel,
  formatShortTimestamp,
  parseFieldOptions,
  getSelectColorStyle,
  parseSelectOptions,
  SELECT_COLORS,
  type SelectOption,
} from "./databaseUtils";

export interface DatabaseCellProps {
  tables?: RelatedTables;
  row: DatabaseRowItem;
  field: DatabaseFieldDef;
  value: unknown;
  autoIdPrefix: string;
  compact?: boolean;
  onChangeValue: (nextVal: unknown) => void | Promise<boolean>;
  onChangeTitle?: (nextTitle: string) => void | Promise<boolean>;
  onChangeIcon?: (nextIcon: string | null) => void;
  onOpenRowPage?: (pageId: string, title: string, icon: string | null) => void;
  onAddSelectOption?: (field: DatabaseFieldDef, newOption: SelectOption) => Promise<void>;
}

export function DatabaseCell({
  tables,
  row,
  field,
  value,
  autoIdPrefix,
  compact = false,
  onChangeValue,
  onChangeTitle,
  onChangeIcon,
  onOpenRowPage,
  onAddSelectOption,
}: DatabaseCellProps) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [failed, setFailed] = useState(false);
  const [saving, setSaving] = useState(false);
  const cancelled = useRef(false);
  const [newOptLabel, setNewOptLabel] = useState("");

  const finish = async (commit: () => void | Promise<boolean>) => {
    if (cancelled.current) {
      cancelled.current = false;
      setEditing(false);
      setFailed(false);
      return;
    }
    if (saving) return;
    setSaving(true);
    try {
      const ok = await commit() !== false;
      setFailed(!ok);
      setEditing(!ok);
    } finally {
      setSaving(false);
    }
  };
  const endInput = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || !["Enter", "Escape"].includes(event.key)) return;
    event.preventDefault();
    cancelled.current = event.key === "Escape";
    event.currentTarget.blur();
  };

  if (field.field_type === "relation") {
    const target = tables?.get(parseFieldOptions(field).targetDatabaseId ?? "");
    return <RelationCell rows={target?.rows} value={value} onChange={onChangeValue} />;
  }
  if (field.field_type === "formula" || field.field_type === "rollup") {
    const display = typeof value === "number" ? String(Number(value.toFixed(6))) : String(value ?? "—");
    return <span className="truncate text-xs tabular-nums text-[var(--cn-text-secondary)]" title={display}>{display}</span>;
  }

  if (field.field_type === "title") {
    const commitTitle = () => {
      const next = draft.trim() || "未命名记录";
      if (next !== row.title) return onChangeTitle?.(next);
    };

    return (
      <div className="group/title flex min-w-0 items-center gap-1.5">
        {onChangeIcon ? (
          <Popover
            trigger={
              <button
                type="button"
                title="更换行图标"
                className="flex h-6 w-6 shrink-0 items-center justify-center rounded text-sm hover:bg-[var(--cn-bg-hover)]"
                onClick={(e) => e.stopPropagation()}
              >
                {row.icon || "📄"}
              </button>
            }
            content={(close) => (
              <EmojiPicker
                onSelect={(em) => {
                  onChangeIcon(em);
                  close();
                }}
                onRemove={
                  row.icon
                    ? () => {
                        onChangeIcon(null);
                        close();
                      }
                    : undefined
                }
              />
            )}
          />
        ) : (
          <span className="shrink-0 text-sm">{row.icon || "📄"}</span>
        )}

        {editing ? (
          <div className="min-w-0 flex-1">
          <input
            type="text"
            autoFocus
            readOnly={saving}
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onBlur={() => void finish(commitTitle)}
            onKeyDown={endInput}
            className="h-7 w-full rounded border border-[var(--cn-accent)] bg-[var(--cn-bg-surface)] px-1.5 text-xs font-medium text-[var(--cn-text-primary)] outline-none"
          />
          {failed && <p className="break-all text-[11px] text-[var(--cn-warning)]">未保存。当前标题为 {row.title}。按 Esc 放弃输入。</p>}
          </div>
        ) : (
          <button
            type="button"
            onClick={() => {
              setDraft(row.title);
              setEditing(true);
            }}
            className="min-w-0 flex-1 truncate text-left text-xs font-medium text-[var(--cn-text-primary)] hover:underline"
          >
            {row.title || "未命名记录"}
          </button>
        )}

        {onOpenRowPage && (
          <button
            type="button"
            title="打开行详情页面"
            onClick={(e) => {
              e.stopPropagation();
              onOpenRowPage(row.page_id, row.title, row.icon);
            }}
            className="inline-flex shrink-0 items-center gap-1 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] px-1.5 py-1.5 text-[10px] text-[var(--cn-text-secondary)] transition-opacity hover:border-[var(--cn-accent)] hover:text-[var(--cn-accent)] md:py-0.5 md:opacity-0 md:group-hover/title:opacity-100"
          >
            <FileText size={10} className="max-md:size-4" />
            {!compact && <span className="max-md:sr-only">打开</span>}
          </button>
        )}
      </div>
    );
  }

  if (field.field_type === "auto_id") {
    return (
      <span className="font-mono text-[11px] text-[var(--cn-text-muted)]"
        title={row.auto_id_suffix ? "离线新增的记录使用了同一编号，后缀用于区分记录。" : undefined}>
        {autoIdLabel(row, autoIdPrefix)}
      </span>
    );
  }

  if (field.field_type === "created_time") {
    return (
      <span className="text-[11px] text-[var(--cn-text-muted)]">
        {formatShortTimestamp(row.created_at)}
      </span>
    );
  }

  if (field.field_type === "updated_time") {
    return (
      <span className="text-[11px] text-[var(--cn-text-muted)]">
        {formatShortTimestamp(row.updated_at)}
      </span>
    );
  }

  if (field.field_type === "checkbox") {
    const checked = Boolean(value);
    return (
      <button
        type="button"
        onClick={() => onChangeValue(!checked)}
        className={`flex size-5 items-center justify-center rounded border transition-colors md:size-4 ${
          checked
            ? "border-[var(--cn-accent)] bg-[var(--cn-accent)] text-white"
            : "border-[var(--cn-border-strong)] bg-[var(--cn-bg-surface)] hover:border-[var(--cn-accent)]"
        }`}
      >
        {checked && <Check size={11} strokeWidth={3} />}
      </button>
    );
  }

  if (field.field_type === "select" || field.field_type === "multi_select") {
    const options = parseSelectOptions(field);
    const isMulti = field.field_type === "multi_select";
    const selectedIds: string[] = isMulti
      ? Array.isArray(value)
        ? value.map(String)
        : []
      : value
        ? [String(value)]
        : [];

    const toggleOpt = (optId: string, close: () => void) => {
      if (isMulti) {
        const next = selectedIds.includes(optId)
          ? selectedIds.filter((id) => id !== optId)
          : [...selectedIds, optId];
        onChangeValue(next);
      } else {
        onChangeValue(selectedIds[0] === optId ? null : optId);
        close();
      }
    };

    const handleCreateOption = async () => {
      const label = newOptLabel.trim();
      if (!label || !onAddSelectOption) return;
      const color = SELECT_COLORS[options.length % SELECT_COLORS.length].key;
      const opt: SelectOption = {
        id: `opt_${Date.now().toString(36)}`,
        label,
        color,
      };
      await onAddSelectOption(field, opt);
      setNewOptLabel("");
      if (isMulti) {
        onChangeValue([...selectedIds, opt.id]);
      } else {
        onChangeValue(opt.id);
      }
    };

    return (
      <Popover
        trigger={
          <button
            type="button"
            className="flex min-h-[24px] w-full flex-wrap items-center gap-1 rounded px-1 py-0.5 text-left hover:bg-[var(--cn-bg-hover)]"
          >
            {selectedIds.length === 0 ? (
              <span className="text-[11px] text-[var(--cn-text-muted)] opacity-60">—</span>
            ) : (
              selectedIds.map((id) => {
                const opt = options.find((o) => o.id === id);
                const st = getSelectColorStyle(opt?.color ?? "gray");
                return (
                  <span
                    key={id}
                    className="inline-flex items-center rounded-full px-2 py-0.5 text-[11px] font-medium"
                    style={{ background: st.bg, color: st.fg }}
                  >
                    {opt?.label ?? id}
                  </span>
                );
              })
            )}
          </button>
        }
        content={(close) => (
          <div className="w-56 space-y-1.5 p-2">
            <div className="text-[11px] font-medium text-[var(--cn-text-muted)]">
              {isMulti ? "选择多个标签" : "选择选项"}
            </div>
            <div className="max-h-48 space-y-1 overflow-y-auto">
              {options.map((opt) => {
                const st = getSelectColorStyle(opt.color);
                const active = selectedIds.includes(opt.id);
                return (
                  <button
                    key={opt.id}
                    type="button"
                    onClick={() => toggleOpt(opt.id, close)}
                    className="flex w-full items-center justify-between rounded px-2 py-1 text-xs hover:bg-[var(--cn-bg-hover)]"
                  >
                    <span
                      className="rounded-full px-2 py-0.5 text-[11px] font-medium"
                      style={{ background: st.bg, color: st.fg }}
                    >
                      {opt.label}
                    </span>
                    {active && <Check size={13} className="text-[var(--cn-accent)]" />}
                  </button>
                );
              })}
            </div>
            {onAddSelectOption && (
              <div className="flex items-center gap-1 border-t border-[var(--cn-border)] pt-1.5">
                <input
                  type="text"
                  value={newOptLabel}
                  onChange={(e) => setNewOptLabel(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      void handleCreateOption();
                    }
                  }}
                  placeholder="新建选项..."
                  className="h-7 min-w-0 flex-1 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-subtle)] px-2 text-xs text-[var(--cn-text-primary)] outline-none"
                />
                <button
                  type="button"
                  onClick={() => void handleCreateOption()}
                  className="flex h-7 w-7 items-center justify-center rounded bg-[var(--cn-accent)] text-white"
                >
                  <Plus size={13} />
                </button>
              </div>
            )}
          </div>
        )}
      />
    );
  }

  if (field.field_type === "date") {
    const strVal = typeof value === "string" ? value.slice(0, 10) : "";
    return (
      <input
        type="date"
        value={strVal}
        onChange={(e) => onChangeValue(e.target.value || null)}
        className="h-6 w-full rounded border border-transparent bg-transparent px-1 text-xs text-[var(--cn-text-primary)] outline-none hover:border-[var(--cn-border)] focus:border-[var(--cn-accent)] focus:bg-[var(--cn-bg-surface)]"
      />
    );
  }

  // Number / Text / Url / Email / Phone inline editor
  const displayStr = value === null || value === undefined ? "" : String(value);

  const commit = () => {
    const trimmed = draft.trim();
    if (draft === displayStr) return;
    if (field.field_type === "number") {
      if (!trimmed) {
        return onChangeValue(null);
      } else {
        const num = Number(trimmed);
        if (Number.isFinite(num)) return onChangeValue(num);
        return Promise.resolve(false);
      }
    } else {
      return onChangeValue(trimmed || null);
    }
  };

  if (editing) {
    return (
      <div className="min-w-0 w-full">
      <input
        type={field.field_type === "number" ? "number" : "text"}
        autoFocus
        readOnly={saving}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={() => void finish(commit)}
        onKeyDown={endInput}
        className="h-7 w-full rounded border border-[var(--cn-accent)] bg-[var(--cn-bg-surface)] px-1.5 text-xs text-[var(--cn-text-primary)] outline-none"
      />
      {failed && <p className="break-all text-[11px] text-[var(--cn-warning)]">未保存。当前值为 {displayStr || "（空）"}。按 Esc 放弃输入。</p>}
      </div>
    );
  }

  return (
    <div
      onClick={() => {
        setDraft(displayStr);
        setEditing(true);
      }}
      className="group/cell flex min-h-[24px] w-full cursor-text items-center justify-between gap-1 rounded px-1 py-0.5 text-xs hover:bg-[var(--cn-bg-hover)]"
    >
      <span
        className={`truncate ${
          displayStr
            ? field.field_type === "url"
              ? "text-[var(--cn-accent)] underline"
              : "text-[var(--cn-text-primary)]"
            : "text-[var(--cn-text-muted)] opacity-50"
        }`}
      >
        {displayStr || "—"}
      </span>
      {field.field_type === "url" && displayStr && (
        <a
          href={displayStr.startsWith("http") ? displayStr : `https://${displayStr}`}
          target="_blank"
          rel="noreferrer"
          onClick={(e) => e.stopPropagation()}
          className="shrink-0 text-[var(--cn-text-muted)] hover:text-[var(--cn-accent)] md:opacity-0 md:group-hover/cell:opacity-100"
        >
          <ExternalLink size={11} />
        </a>
      )}
    </div>
  );
}
