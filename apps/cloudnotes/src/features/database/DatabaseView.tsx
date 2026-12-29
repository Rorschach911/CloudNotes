import type {
  DatabaseFieldDef,
  DatabaseFieldType,
  DatabaseFullData,
  DatabaseRowItem,
  DatabaseViewDef,
  DatabaseViewType,
  PageExportFormat,
} from "@cloudnotes/shared-types";
import { Badge, Button, EmojiPicker, IconButton, Popover, useToast } from "@cloudnotes/ui";
import { printWebPage } from "@/lib/web";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  ArrowUpDown,
  Calendar as CalendarIcon,
  ChevronLeft,
  ChevronRight,
  Columns3,
  Download,
  Eye,
  EyeOff,
  FileCode2,
  FileText,
  Filter,
  GanttChart,
  LayoutGrid,
  List as ListIcon,
  Loader2,
  Plus,
  Search,
  Smile,
  Table2,
  Trash2,
  X,
} from "lucide-react";
import React, { useCallback, useMemo, useRef, useState } from "react";
import {
  createDatabaseField,
  createDatabaseRow,
  createDatabaseView,
  deleteDatabaseField,
  deleteDatabaseRow,
  deleteDatabaseView,
  exportPageDocument,
  isTauriRuntime,
  formatAppError,
  getDatabase,
  getDatabaseByPageId,
  updateDatabase,
  updateDatabaseField,
  updateDatabaseRow,
  updateDatabaseView,
} from "@/lib/ipc";
import { useTabsStore } from "@/stores/tabsStore";
import { useDatabaseRefresh } from "./refresh";
import { DatabaseCell } from "./DatabaseCell";
import { CellConflicts } from "./CellConflicts";
import { AdvancedFields, Automation, buildFieldOptions, useRelatedTables } from "./AdvancedFields";
import { cellPatch, projectRows } from "./computed";
import { Timeline } from "./Timeline";
import {
  applyFiltersAndSorts,
  computeColumnAggregation,
  FIELD_TYPE_META,
  getSelectColorStyle,
  parseFieldOptions,
  parseRowValues,
  parseSelectOptions,
  parseViewConfig,
  VIEW_TYPE_META,
  type AggregationType,
  type FilterOperator,
  type FieldOptions,
  type SelectOption,
  type ViewConfig,
} from "./databaseUtils";

export interface DatabaseViewProps {
  workspaceId: string;
  /** Full-page mode resolves database by its backing page_id */
  pageId?: string;
  /** Inline mode resolves database directly by database_id */
  databaseId?: string;
  initialViewId?: string | null;
  pane?: "left" | "right";
  inline?: boolean;
}

const AGGREGATION_OPTIONS: Array<{ value: AggregationType; label: string }> = [
  { value: "none", label: "无统计" },
  { value: "count", label: "总计数" },
  { value: "not_empty", label: "非空数" },
  { value: "empty", label: "为空数" },
  { value: "sum", label: "求和" },
  { value: "avg", label: "均值" },
  { value: "min", label: "最小值" },
  { value: "max", label: "最大值" },
];

const ADDABLE_FIELD_TYPES: DatabaseFieldType[] = [
  "text",
  "number",
  "select",
  "multi_select",
  "checkbox",
  "date",
  "url",
  "email",
  "phone",
  "created_time",
  "updated_time",
  "auto_id",
  "relation",
  "rollup",
  "formula",
];

function ViewIcon({ type }: { type: DatabaseViewType }) {
  switch (type) {
    case "timeline":
      return <GanttChart size={13} />;
    case "board":
      return <Columns3 size={13} />;
    case "calendar":
      return <CalendarIcon size={13} />;
    case "gallery":
      return <LayoutGrid size={13} />;
    case "list":
      return <ListIcon size={13} />;
    default:
      return <Table2 size={13} />;
  }
}

export function DatabaseView(props: DatabaseViewProps) {
  return <DatabaseViewContent key={JSON.stringify([props.workspaceId, props.databaseId, props.pageId])} {...props} />;
}

function DatabaseViewContent({
  workspaceId,
  pageId,
  databaseId,
  initialViewId,
  pane = "left",
  inline = false,
}: DatabaseViewProps) {
  const { pushToast } = useToast();
  const openPage = useTabsStore((s) => s.openPage);
  const syncTabMeta = useTabsStore((s) => s.syncTabMeta);

  const [data, setData] = useState<DatabaseFullData | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [activeViewId, setActiveViewId] = useState<string | null>(initialViewId ?? null);

  // Header draft
  const [titleDraft, setTitleDraft] = useState("");
  const [descDraft, setDescDraft] = useState("");
  const titleInputRef = useRef<HTMLInputElement | null>(null);
  const titleDirty = useRef<string | null>(null);
  const descriptionDirty = useRef<string | null>(null);
  const [unsavedTitle, setUnsavedTitle] = useState(false);
  const [unsavedDescription, setUnsavedDescription] = useState(false);

  // Toolbar search
  const [searchQuery, setSearchQuery] = useState("");

  // Add Field form
  const [newFieldName, setNewFieldName] = useState("");
  const [newFieldType, setNewFieldType] = useState<DatabaseFieldType>("text");
  const [newOptions, setNewOptions] = useState<FieldOptions>({});
  const tables = useRelatedTables(workspaceId, data?.fields, data);
  const projectedRows = useMemo(() => data ? projectRows(data.rows, data.fields, tables) : [], [data, tables]);

  // Calendar state (YYYY-MM)
  const [calendarMonth, setCalendarMonth] = useState(() => {
    const now = new Date();
    return { year: now.getFullYear(), month: now.getMonth() };
  });

  // Dragging row id on Board view
  const [draggingRowId, setDraggingRowId] = useState<string | null>(null);
  const printRef = useRef<HTMLDivElement>(null);
  const [exportingFormat, setExportingFormat] = useState<PageExportFormat | null>(null);

  const handleExportDatabase = async (format: PageExportFormat, close?: () => void) => {
    if (!data?.database.page_id) return;
    close?.();
    const ext = format === "markdown" ? "md" : format === "docx" ? "docx" : "pdf";
    const filterName =
      format === "markdown"
        ? "Markdown 文档"
        : format === "docx"
          ? "Word 文档 (.docx)"
          : "PDF 文档 (.pdf)";
    const safeTitle = (titleDraft.trim() || data.database.title || "多维表")
      .replace(/[\\/:*?"<>|]/g, "_")
      .slice(0, 80);
    try {
      if (!isTauriRuntime() && format === "pdf") {
        printWebPage(printRef.current);
        return;
      }
      const targetPath = isTauriRuntime() ? await saveDialog({
        title: `导出多维表为 ${filterName}`,
        defaultPath: `${safeTitle}.${ext}`,
        filters: [{ name: filterName, extensions: [ext] }],
      }) : "";
      if (targetPath === null) return;
      setExportingFormat(format);
      const res = await exportPageDocument({
        workspace_id: workspaceId,
        page_id: data.database.page_id,
        format,
        output_file_path: targetPath,
      });
      pushToast({
        title: `多维表已导出为 ${ext.toUpperCase()}`,
        description: res.output_path,
        variant: "success",
      });
    } catch (err) {
      pushToast({
        title: `导出 ${ext.toUpperCase()} 失败`,
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setExportingFormat(null);
    }
  };

  const loadData = useCallback(
    async (silent: boolean, current: () => boolean) => {
      if (!silent) {
        setLoading(true);
        setError(null);
      }
      try {
        let fetched: DatabaseFullData | null = null;
        if (databaseId) {
          fetched = await getDatabase(workspaceId, databaseId);
        } else if (pageId) {
          fetched = await getDatabaseByPageId(workspaceId, pageId);
        }
        if (!current()) return;
        if (!fetched) {
          setError("未找到对应的多维表数据");
          return;
        }
        setData(fetched);
        if (titleDirty.current === null) setTitleDraft(fetched.database.title);
        if (descriptionDirty.current === null) setDescDraft(fetched.database.description);
        if (fetched.database.page_id) {
          syncTabMeta(fetched.database.page_id, {
            title: fetched.database.title,
            icon: fetched.database.icon,
          });
        }
        setActiveViewId((prev) => {
          if (prev && fetched?.views.some((v) => v.id === prev)) return prev;
          return fetched?.views[0]?.id ?? null;
        });
      } catch (err) {
        if (!silent && current()) setError(formatAppError(err));
      } finally {
        if (current()) setLoading(false);
      }
    },
    [workspaceId, pageId, databaseId, syncTabMeta],
  );

  const refresh = useDatabaseRefresh(workspaceId, loadData);

  const activeView: DatabaseViewDef | null = useMemo(() => {
    if (!data || data.views.length === 0) return null;
    return data.views.find((v) => v.id === activeViewId) ?? data.views[0];
  }, [data, activeViewId]);

  const viewConfig: ViewConfig = useMemo(() => parseViewConfig(activeView), [activeView]);

  const visibleFields = useMemo(() => {
    if (!data) return [];
    const hidden = new Set(viewConfig.hiddenFieldIds ?? []);
    return data.fields.filter((f) => f.is_primary || (!hidden.has(f.id) && f.is_visible));
  }, [data, viewConfig]);

  const filteredRows = useMemo(() => {
    if (!data) return [];
    return applyFiltersAndSorts(
      projectedRows,
      data.fields,
      viewConfig,
      searchQuery,
      data.database.auto_id_prefix,
    );
  }, [data, viewConfig, searchQuery, projectedRows]);

  const saveViewConfig = async (patch: Partial<ViewConfig>) => {
    if (!data || !activeView) return;
    const nextCfg: ViewConfig = { ...viewConfig, ...patch };
    const nextJson = JSON.stringify(nextCfg);
    setData((prev) =>
      prev
        ? {
            ...prev,
            views: prev.views.map((v) =>
              v.id === activeView.id ? { ...v, config_json: nextJson } : v,
            ),
          }
        : prev,
    );
    try {
      await updateDatabaseView({
        workspace_id: workspaceId,
        database_id: data.database.id,
        view_id: activeView.id,
        config_json: nextJson,
      });
    } catch (err) {
      pushToast({ title: "保存视图配置失败", description: formatAppError(err), variant: "error" });
    }
  };

  const commitTitle = async (overrideTitle?: string) => {
    if (!data) return;
    const submitted = overrideTitle ?? titleDraft;
    const next = submitted.trim() || "未命名多维表";
    if (next === data.database.title) {
      titleDirty.current = null;
      setUnsavedTitle(false);
      return;
    }
    titleDirty.current = submitted;
    try {
      const updated = await refresh.write(updateDatabase({
        workspace_id: workspaceId,
        database_id: data.database.id,
        expected_title: data.database.title,
        title: next,
      }));
      setData((prev) => (prev && prev.database.hlc <= updated.hlc ? { ...prev, database: updated } : prev));
      if (titleDirty.current === submitted) {
        titleDirty.current = null;
        setUnsavedTitle(false);
        setTitleDraft(updated.title);
      }
      if (updated.page_id) {
        syncTabMeta(updated.page_id, { title: updated.title });
      }
    } catch (err) {
      pushToast({ title: "重命名多维表失败", description: formatAppError(err), variant: "error" });
      setUnsavedTitle(true);
      refresh.refresh();
    }
  };

  const commitDescription = async () => {
    if (!data) return;
    if (descDraft === data.database.description) {
      descriptionDirty.current = null;
      setUnsavedDescription(false);
      return;
    }
    try {
      const updated = await refresh.write(updateDatabase({
        workspace_id: workspaceId, database_id: data.database.id,
        description: descDraft, expected_description: data.database.description,
      }));
      if (descriptionDirty.current === descDraft) {
        descriptionDirty.current = null;
        setUnsavedDescription(false);
      }
      setData((prev) => (prev && prev.database.hlc <= updated.hlc ? { ...prev, database: updated } : prev));
    } catch (err) {
      pushToast({ title: "保存描述失败", description: formatAppError(err), variant: "error" });
      setUnsavedDescription(true);
      refresh.refresh();
    }
  };

  const insertEmojiIntoTitle = (emoji: string) => {
    const input = titleInputRef.current;
    const start = input?.selectionStart ?? titleDraft.length;
    const end = input?.selectionEnd ?? titleDraft.length;
    const nextTitle = `${titleDraft.slice(0, start)}${emoji}${titleDraft.slice(end)}`;
    setTitleDraft(nextTitle);
    void commitTitle(nextTitle);
    window.setTimeout(() => {
      if (titleInputRef.current) {
        const pos = start + emoji.length;
        titleInputRef.current.focus();
        titleInputRef.current.setSelectionRange(pos, pos);
      }
    }, 0);
  };

  const handleSetDbIcon = async (icon: string | null) => {
    if (!data) return;
    try {
      const updated = await updateDatabase({
        workspace_id: workspaceId,
        database_id: data.database.id,
        icon: icon ?? "",
      });
      setData((prev) => (prev ? { ...prev, database: updated } : prev));
      if (updated.page_id) {
        syncTabMeta(updated.page_id, { icon: updated.icon });
      }
    } catch (err) {
      pushToast({ title: "更新图标失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleCreateRow = async (presetValues?: Record<string, unknown>, title?: string) => {
    if (!data) return;
    try {
      const created = await createDatabaseRow({
        workspace_id: workspaceId,
        database_id: data.database.id,
        title: title ?? "新记录",
        icon: "📄",
        values_json: presetValues ? JSON.stringify(presetValues) : undefined,
      });
      setData((prev) => (prev ? { ...prev, rows: [...prev.rows, created] } : prev));
    } catch (err) {
      pushToast({ title: "新建记录失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleUpdateRowCell = async (
    row: DatabaseRowItem, fieldId: string, nextVal: unknown, resolveVersions?: string[],
  ) => {
    if (!data) return false;
    const raw = data.rows.find((r) => r.id === row.id);
    if (!raw) return false;
    try {
      const updated = await refresh.write(updateDatabaseRow({
        workspace_id: workspaceId,
        database_id: data.database.id,
        row_id: row.id,
        ...cellPatch(raw, fieldId, nextVal),
        resolve_cell_hlcs: resolveVersions,
      }));
      setData((prev) =>
        prev ? { ...prev, rows: prev.rows.map((r) => (r.id === updated.id && r.hlc < updated.hlc ? updated : r)) } : prev,
      );
      return true;
    } catch (err) {
      pushToast({ title: "保存单元格失败", description: formatAppError(err), variant: "error" });
      refresh.refresh();
      return false;
    }
  };

  const handleUpdateRowMeta = async (
    row: DatabaseRowItem,
    patch: { title?: string; icon?: string | null },
  ) => {
    if (!data) return false;
    try {
      const updated = await refresh.write(updateDatabaseRow({
        workspace_id: workspaceId,
        database_id: data.database.id,
        row_id: row.id,
        title: patch.title,
        expected_title: patch.title === undefined ? undefined : row.title,
        icon: patch.icon === undefined ? undefined : (patch.icon ?? ""),
      }));
      setData((prev) =>
        prev ? { ...prev, rows: prev.rows.map((r) => (r.id === updated.id && r.hlc < updated.hlc ? updated : r)) } : prev,
      );
      return true;
    } catch (err) {
      pushToast({ title: "更新记录失败", description: formatAppError(err), variant: "error" });
      refresh.refresh();
      return false;
    }
  };

  const handleDeleteRow = async (row: DatabaseRowItem) => {
    if (!data) return;
    try {
      await deleteDatabaseRow(workspaceId, data.database.id, row.id);
      setData((prev) =>
        prev ? { ...prev, rows: prev.rows.filter((r) => r.id !== row.id) } : prev,
      );
    } catch (err) {
      pushToast({ title: "删除记录失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleAddField = async (close?: () => void) => {
    if (!data) return;
    const name = newFieldName.trim() || FIELD_TYPE_META[newFieldType].label;
    try {
      const created = await createDatabaseField({
        workspace_id: workspaceId,
        database_id: data.database.id,
        name,
        field_type: newFieldType,
        options_json: buildFieldOptions(newFieldType, newOptions, data.fields),
      });
      setData((prev) => (prev ? { ...prev, fields: [...prev.fields, created] } : prev));
      setNewFieldName("");
      setNewOptions({});
      setNewFieldType("text");
      close?.();
    } catch (err) {
      pushToast({ title: "新增字段失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleDeleteField = async (field: DatabaseFieldDef) => {
    if (!data || field.is_primary) return;
    try {
      await deleteDatabaseField(workspaceId, data.database.id, field.id);
      setData((prev) =>
        prev ? { ...prev, fields: prev.fields.filter((f) => f.id !== field.id) } : prev,
      );
    } catch (err) {
      pushToast({ title: "删除字段失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleAddSelectOption = async (field: DatabaseFieldDef, newOpt: SelectOption) => {
    if (!data) return;
    const opts = parseFieldOptions(field);
    const existing = parseSelectOptions(field);
    const nextJson = JSON.stringify({ ...opts, choices: [...existing, newOpt] });
    try {
      const updated = await updateDatabaseField({
        workspace_id: workspaceId,
        database_id: data.database.id,
        field_id: field.id,
        options_json: nextJson,
      });
      setData((prev) =>
        prev
          ? { ...prev, fields: prev.fields.map((f) => (f.id === updated.id ? updated : f)) }
          : prev,
      );
    } catch (err) {
      pushToast({ title: "添加选项失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleCreateView = async (viewType: DatabaseViewType, close?: () => void) => {
    if (!data) return;
    try {
      const created = await createDatabaseView({
        workspace_id: workspaceId,
        database_id: data.database.id,
        name: `${VIEW_TYPE_META[viewType].label}视图`,
        view_type: viewType,
      });
      setData((prev) => (prev ? { ...prev, views: [...prev.views, created] } : prev));
      setActiveViewId(created.id);
      close?.();
    } catch (err) {
      pushToast({ title: "新增视图失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleDeleteView = async (view: DatabaseViewDef) => {
    if (!data || data.views.length <= 1) return;
    try {
      await deleteDatabaseView(workspaceId, data.database.id, view.id);
      const remaining = data.views.filter((v) => v.id !== view.id);
      setData((prev) => (prev ? { ...prev, views: remaining } : prev));
      if (activeViewId === view.id) {
        setActiveViewId(remaining[0]?.id ?? null);
      }
    } catch (err) {
      pushToast({ title: "删除视图失败", description: formatAppError(err), variant: "error" });
    }
  };

  const handleOpenRowPage = (rowPageId: string, title: string, icon: string | null) => {
    openPage({
      workspaceId,
      pageId: rowPageId,
      title: title || "记录详情",
      icon: icon ?? "📄",
      pane,
    });
  };

  if (loading) {
    return (
      <div className="flex h-48 items-center justify-center gap-2 text-xs text-[var(--cn-text-muted)]">
        <Loader2 size={15} className="animate-spin" /> 加载加密多维表...
      </div>
    );
  }

  if (error || !data) {
    return (
      <div className="rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-6 text-center text-xs text-[var(--cn-danger)]">
        {error || "无法加载多维表"}
      </div>
    );
  }

  const selectFields = data.fields.filter((f) => f.field_type === "select");
  const dateFields = data.fields.filter((f) => f.field_type === "date");

  const boardGroupField =
    selectFields.find((f) => f.id === viewConfig.groupByFieldId) ?? selectFields[0] ?? null;
  const calendarDateField =
    dateFields.find((f) => f.id === viewConfig.dateFieldId) ?? dateFields[0] ?? null;

  const currentViewType: DatabaseViewType = activeView?.view_type ?? "table";

  return (
    <div
      className={
        inline
          ? "cn-database rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-2 shadow-sm md:p-3.5"
          : "cn-database flex h-full flex-col overflow-hidden bg-[var(--cn-bg-app)]"
      }
    >
      <div ref={printRef} {...refresh.events} className={inline ? "" : "flex-1 overflow-y-auto px-3 py-3 md:px-10 md:py-6"}>
        <div className={inline ? "space-y-2 md:space-y-0" : "mx-auto max-w-6xl space-y-2.5 md:space-y-4"}>
          {/* Database Header */}
          <div className="flex items-center gap-1 md:flex-wrap md:gap-2">
            <Popover
              trigger={
                <button
                  type="button"
                  title="更换多维表图标"
                  className={`flex items-center justify-center rounded-lg hover:bg-[var(--cn-bg-hover)] ${
                    inline ? "h-8 w-8 text-xl" : "h-8 w-8 text-xl md:h-10 md:w-10 md:text-3xl"
                  }`}
                >
                  {data.database.icon || "🗂️"}
                </button>
              }
              content={(close) => (
                <EmojiPicker
                  onSelect={(em) => {
                    void handleSetDbIcon(em);
                    close();
                  }}
                />
              )}
            />

            <input
              ref={titleInputRef}
              type="text"
              value={titleDraft}
              onChange={(e) => { titleDirty.current = e.target.value; setTitleDraft(e.target.value); }}
              onBlur={() => void commitTitle()}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  e.currentTarget.blur();
                }
              }}
              placeholder="输入多维表标题..."
              className={`min-w-0 flex-1 border-0 bg-transparent font-bold tracking-tight text-[var(--cn-text-primary)] outline-none placeholder:text-[var(--cn-text-muted)] ${
                inline ? "text-base" : "text-xl md:text-3xl"
              }`}
            />

            {/* Insert Emoji into Database Title */}
            <Popover
              placement="bottom-end"
              trigger={
                <IconButton label="在标题中插入 Emoji 表情" size="sm">
                  <Smile size={15} />
                </IconButton>
              }
              content={(close) => (
                <EmojiPicker
                  autoFocusSearch
                  onSelect={(em) => {
                    insertEmojiIntoTitle(em);
                    close();
                  }}
                />
              )}
            />

            <Badge variant="default" size="sm">
              {filteredRows.length} 条记录
            </Badge>

            {!inline && data.database.page_id && (
              <Popover
                placement="bottom-end"
                trigger={
                  <Button
                    variant="ghost"
                    size="sm"
                    loading={exportingFormat !== null}
                    leftIcon={<Download size={13} />}
                  >
                    <span className="max-md:sr-only">导出</span>
                  </Button>
                }
                content={(close) => (
                  <div className="w-44 space-y-1 p-1.5 text-xs">
                    <button
                      type="button"
                      onClick={() => void handleExportDatabase("markdown", close)}
                      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                    >
                      <FileCode2 size={14} className="text-[var(--cn-accent)]" />
                      <span>Markdown (.md)</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleExportDatabase("docx", close)}
                      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                    >
                      <FileText size={14} className="text-[#2563eb]" />
                      <span>Word (.docx)</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleExportDatabase("pdf", close)}
                      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                    >
                      <Download size={14} className="text-[#dc2626]" />
                      <span>{isTauriRuntime() ? "PDF (.pdf)" : "打印 / 另存为 PDF"}</span>
                    </button>
                  </div>
                )}
              />
            )}
          </div>

          {!inline && (
            <input
              type="text"
              value={descDraft}
              onChange={(e) => { descriptionDirty.current = e.target.value; setDescDraft(e.target.value); }}
              onBlur={() => void commitDescription()}
              placeholder="添加多维表描述…"
              className="w-full border-0 bg-transparent text-[13px] text-[var(--cn-text-muted)] outline-none md:text-xs"
            />
          )}

          {(unsavedTitle || unsavedDescription) && (
            <div role="alert" className="space-y-2 break-all rounded-lg bg-[var(--cn-warning-soft)] p-3 text-xs print:hidden">
              <p>输入未保存，已保留在上方输入框中。请核对后重新编辑并保存。</p>
              {unsavedTitle && <p>当前表名为 {data.database.title}</p>}
              {unsavedDescription && <p>当前描述为 {data.database.description || "（空）"}</p>}
              <Button size="sm" variant="secondary" onClick={() => {
                if (unsavedTitle) {
                  titleDirty.current = null;
                  setTitleDraft(data.database.title);
                  setUnsavedTitle(false);
                }
                if (unsavedDescription) {
                  descriptionDirty.current = null;
                  setDescDraft(data.database.description);
                  setUnsavedDescription(false);
                }
              }}>放弃未保存的输入</Button>
            </div>
          )}
          <CellConflicts data={data} tables={tables} resolve={handleUpdateRowCell} />

          {/* View Tabs + Toolbar */}
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--cn-border)] pb-2">
            {/* Views */}
            <div className="flex items-center gap-1 max-md:w-full max-md:overflow-x-auto max-md:whitespace-nowrap md:flex-wrap">
              {data.views.map((v) => {
                const active = v.id === activeView?.id;
                return (
                  <div
                    key={v.id}
                    className={`group flex min-h-9 shrink-0 items-center gap-1 rounded-md px-2.5 py-1 text-[13px] transition-colors md:min-h-0 md:text-xs ${
                      active
                        ? "bg-[var(--cn-accent-soft)] font-medium text-[var(--cn-accent)]"
                        : "text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)]"
                    }`}
                  >
                    <button
                      type="button"
                      onClick={() => setActiveViewId(v.id)}
                      aria-pressed={active}
                      className="flex items-center gap-1.5 max-md:min-h-7"
                    >
                      <ViewIcon type={v.view_type} />
                      <span>{v.name}</span>
                    </button>
                    {data.views.length > 1 && (
                      <button
                        type="button"
                        title="删除视图"
                        onClick={() => void handleDeleteView(v)}
                        className={`ml-0.5 rounded p-1.5 hover:bg-[var(--cn-bg-hover)] md:p-0.5 md:opacity-0 md:group-hover:opacity-100 ${active ? "" : "max-md:hidden"}`}
                      >
                        <X size={11} />
                      </button>
                    )}
                  </div>
                );
              })}

              <Popover
                trigger={
                  <button
                    type="button"
                    className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs text-[var(--cn-text-muted)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
                  >
                    <Plus size={13} /> 视图
                  </button>
                }
                content={(close) => (
                  <div className="w-40 space-y-1 p-1.5">
                    {(["table", "board", "calendar", "gallery", "list", "timeline"] as DatabaseViewType[]).map(
                      (vt) => (
                        <button
                          key={vt}
                          type="button"
                          onClick={() => void handleCreateView(vt, close)}
                          className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-xs text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                        >
                          <ViewIcon type={vt} />
                          <span>{VIEW_TYPE_META[vt].label}视图</span>
                        </button>
                      ),
                    )}
                  </div>
                )}
              />
            </div>

            {/* Right Actions: Search, Filter, Sort, Fields, New Row */}
            <div className="cn-database-actions flex flex-wrap items-center gap-1.5">
              <div className="relative">
                <Search
                  size={12}
                  className="pointer-events-none absolute top-1/2 left-2 -translate-y-1/2 text-[var(--cn-text-muted)]"
                />
                <input
                  type="text"
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  placeholder="筛选当前表..."
                  className="h-7 w-32 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] pr-2 pl-6 text-xs text-[var(--cn-text-primary)] outline-none focus:border-[var(--cn-accent)] sm:w-40"
                />
              </div>

              {/* Filter Popover */}
              <Popover
                placement="bottom-end"
                trigger={
                  <Button
                    variant={(viewConfig.filters?.length ?? 0) > 0 ? "primary" : "ghost"}
                    size="sm"
                    leftIcon={<Filter size={12} />}
                  >
                    筛选
                    {(viewConfig.filters?.length ?? 0) > 0 ? ` (${viewConfig.filters?.length})` : ""}
                  </Button>
                }
                content={() => {
                  const rules = viewConfig.filters ?? [];
                  return (
                    <div className="w-80 space-y-2 p-2.5 text-xs">
                      <div className="flex items-center justify-between">
                        <span className="font-semibold text-[var(--cn-text-primary)]">条件筛选</span>
                        <select
                          value={viewConfig.filterMatch ?? "and"}
                          onChange={(e) =>
                            void saveViewConfig({
                              filterMatch: e.target.value as "and" | "or",
                            })
                          }
                          className="rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-1.5 py-0.5 text-[11px]"
                        >
                          <option value="and">满足全部 (AND)</option>
                          <option value="or">满足任一 (OR)</option>
                        </select>
                      </div>

                      {rules.length === 0 ? (
                        <div className="py-2 text-center text-[var(--cn-text-muted)]">
                          暂无筛选条件
                        </div>
                      ) : (
                        <div className="space-y-1.5">
                          {rules.map((r) => (
                            <div key={r.id} className="flex items-center gap-1">
                              <select
                                value={r.fieldId}
                                onChange={(e) =>
                                  void saveViewConfig({
                                    filters: rules.map((x) =>
                                      x.id === r.id ? { ...x, fieldId: e.target.value } : x,
                                    ),
                                  })
                                }
                                className="h-7 w-24 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-1 text-[11px]"
                              >
                                {data.fields.map((f) => (
                                  <option key={f.id} value={f.id}>
                                    {f.name}
                                  </option>
                                ))}
                              </select>
                              <select
                                value={r.op}
                                onChange={(e) =>
                                  void saveViewConfig({
                                    filters: rules.map((x) =>
                                      x.id === r.id
                                        ? { ...x, op: e.target.value as FilterOperator }
                                        : x,
                                    ),
                                  })
                                }
                                className="h-7 w-20 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-1 text-[11px]"
                              >
                                <option value="contains">包含</option>
                                <option value="not_contains">不包含</option>
                                <option value="eq">等于</option>
                                <option value="neq">不等于</option>
                                <option value="not_empty">非空</option>
                                <option value="is_empty">为空</option>
                                <option value="gt">大于</option>
                                <option value="lt">小于</option>
                                <option value="is_checked">已勾选</option>
                                <option value="is_unchecked">未勾选</option>
                              </select>
                              {!["is_empty", "not_empty", "is_checked", "is_unchecked"].includes(
                                r.op,
                              ) && (
                                <input
                                  type="text"
                                  value={r.value}
                                  onChange={(e) =>
                                    void saveViewConfig({
                                      filters: rules.map((x) =>
                                        x.id === r.id ? { ...x, value: e.target.value } : x,
                                      ),
                                    })
                                  }
                                  placeholder="值..."
                                  className="h-7 min-w-0 flex-1 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-1.5 text-[11px]"
                                />
                              )}
                              <button
                                type="button"
                                onClick={() =>
                                  void saveViewConfig({
                                    filters: rules.filter((x) => x.id !== r.id),
                                  })
                                }
                                className="rounded p-1 text-[var(--cn-text-muted)] hover:text-[var(--cn-danger)]"
                              >
                                <X size={12} />
                              </button>
                            </div>
                          ))}
                        </div>
                      )}

                      <button
                        type="button"
                        onClick={() =>
                          void saveViewConfig({
                            filters: [
                              ...rules,
                              {
                                id: `f_${Date.now().toString(36)}`,
                                fieldId: data.fields[0]?.id ?? "",
                                op: "contains",
                                value: "",
                              },
                            ],
                          })
                        }
                        className="flex w-full items-center justify-center gap-1 rounded border border-dashed border-[var(--cn-border-strong)] py-1 text-[11px] text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)]"
                      >
                        <Plus size={12} /> 添加筛选条件
                      </button>
                    </div>
                  );
                }}
              />

              {/* Sort Popover */}
              <Popover
                placement="bottom-end"
                trigger={
                  <Button
                    variant={(viewConfig.sorts?.length ?? 0) > 0 ? "primary" : "ghost"}
                    size="sm"
                    leftIcon={<ArrowUpDown size={12} />}
                  >
                    排序
                    {(viewConfig.sorts?.length ?? 0) > 0 ? ` (${viewConfig.sorts?.length})` : ""}
                  </Button>
                }
                content={() => {
                  const sorts = viewConfig.sorts ?? [];
                  return (
                    <div className="w-64 space-y-2 p-2.5 text-xs">
                      <div className="font-semibold text-[var(--cn-text-primary)]">排序规则</div>
                      {sorts.map((s, idx) => (
                        <div key={`${s.fieldId}-${idx}`} className="flex items-center gap-1">
                          <select
                            value={s.fieldId}
                            onChange={(e) =>
                              void saveViewConfig({
                                sorts: sorts.map((x, i) =>
                                  i === idx ? { ...x, fieldId: e.target.value } : x,
                                ),
                              })
                            }
                            className="h-7 min-w-0 flex-1 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-1 text-[11px]"
                          >
                            {data.fields.map((f) => (
                              <option key={f.id} value={f.id}>
                                {f.name}
                              </option>
                            ))}
                          </select>
                          <select
                            value={s.direction}
                            onChange={(e) =>
                              void saveViewConfig({
                                sorts: sorts.map((x, i) =>
                                  i === idx
                                    ? { ...x, direction: e.target.value as "asc" | "desc" }
                                    : x,
                                ),
                              })
                            }
                            className="h-7 w-16 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-1 text-[11px]"
                          >
                            <option value="asc">升序</option>
                            <option value="desc">降序</option>
                          </select>
                          <button
                            type="button"
                            onClick={() =>
                              void saveViewConfig({
                                sorts: sorts.filter((_, i) => i !== idx),
                              })
                            }
                            className="rounded p-1 text-[var(--cn-text-muted)] hover:text-[var(--cn-danger)]"
                          >
                            <X size={12} />
                          </button>
                        </div>
                      ))}
                      <button
                        type="button"
                        onClick={() =>
                          void saveViewConfig({
                            sorts: [
                              ...sorts,
                              { fieldId: data.fields[0]?.id ?? "", direction: "asc" },
                            ],
                          })
                        }
                        className="flex w-full items-center justify-center gap-1 rounded border border-dashed border-[var(--cn-border-strong)] py-1 text-[11px] text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)]"
                      >
                        <Plus size={12} /> 添加排序字段
                      </button>
                    </div>
                  );
                }}
              />

              {/* Fields Management Popover */}
              <Automation fields={data.fields} save={async (field, rule) => {
                try {
                  const updated = await updateDatabaseField({
                    workspace_id: workspaceId, database_id: data.database.id, field_id: field.id,
                    options_json: JSON.stringify({ ...parseFieldOptions(field), automation: rule }),
                  });
                  setData((prev) => prev ? {
                    ...prev, fields: prev.fields.map((f) => f.id === updated.id ? updated : f),
                  } : prev);
                  pushToast({ title: rule ? "自动化规则已保存" : "自动化规则已删除", variant: "success" });
                } catch (cause) {
                  pushToast({ title: "自动化规则保存失败", description: formatAppError(cause), variant: "error" });
                }
              }} />
              <Popover
                placement="bottom-end"
                trigger={
                  <Button variant="ghost" size="sm" leftIcon={<Eye size={12} />}>
                    字段<span className="max-md:sr-only"> ({visibleFields.length}/{data.fields.length})</span>
                  </Button>
                }
                content={(close) => {
                  const hiddenSet = new Set(viewConfig.hiddenFieldIds ?? []);
                  return (
                    <div className="max-h-[70vh] w-72 space-y-2.5 overflow-y-auto p-2.5 text-xs">
                      <div className="font-semibold text-[var(--cn-text-primary)]">字段显示与管理</div>
                      <div className="max-h-48 space-y-1 overflow-y-auto">
                        {data.fields.map((f) => {
                          const isHidden = hiddenSet.has(f.id);
                          return (
                            <div
                              key={f.id}
                              className="flex items-center justify-between gap-2 rounded px-1.5 py-1 hover:bg-[var(--cn-bg-hover)]"
                            >
                              <span className="flex min-w-0 items-center gap-1.5 truncate">
                                <span className="text-[11px] text-[var(--cn-text-muted)]">
                                  {FIELD_TYPE_META[f.field_type]?.icon}
                                </span>
                                <span className="truncate text-[var(--cn-text-primary)]">
                                  {f.name}
                                </span>
                              </span>
                              <div className="flex shrink-0 items-center gap-1">
                                {!f.is_primary && (
                                  <>
                                    <button
                                      type="button"
                                      title={isHidden ? "显示字段" : "隐藏字段"}
                                      onClick={() => {
                                        const next = isHidden
                                          ? (viewConfig.hiddenFieldIds ?? []).filter(
                                              (id) => id !== f.id,
                                            )
                                          : [...(viewConfig.hiddenFieldIds ?? []), f.id];
                                        void saveViewConfig({ hiddenFieldIds: next });
                                      }}
                                      className="rounded p-1 text-[var(--cn-text-muted)] hover:text-[var(--cn-text-primary)]"
                                    >
                                      {isHidden ? <EyeOff size={12} /> : <Eye size={12} />}
                                    </button>
                                    <button
                                      type="button"
                                      title="删除字段"
                                      onClick={() => void handleDeleteField(f)}
                                      className="rounded p-1 text-[var(--cn-text-muted)] hover:text-[var(--cn-danger)]"
                                    >
                                      <Trash2 size={12} />
                                    </button>
                                  </>
                                )}
                              </div>
                            </div>
                          );
                        })}
                      </div>

                      <div className="space-y-1.5 border-t border-[var(--cn-border)] pt-2">
                        <div className="text-[11px] font-medium text-[var(--cn-text-muted)]">
                          新增属性列
                        </div>
                        <div className="flex items-center gap-1">
                          <input
                            type="text"
                            value={newFieldName}
                            onChange={(e) => setNewFieldName(e.target.value)}
                            placeholder="字段名..."
                            className="h-7 min-w-0 flex-1 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 text-xs"
                          />
                          <select
                            value={newFieldType}
                            onChange={(e) => { setNewFieldType(e.target.value as DatabaseFieldType); setNewOptions({}); }}
                            className="h-7 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-1.5 text-xs"
                          >
                            {ADDABLE_FIELD_TYPES.map((ft) => (
                              <option key={ft} value={ft}>
                                {FIELD_TYPE_META[ft].label}
                              </option>
                            ))}
                          </select>
                        </div>
                        <AdvancedFields workspaceId={workspaceId} fields={data.fields} type={newFieldType}
                          options={newOptions} setOptions={setNewOptions} tables={tables} />
                        <Button
                          variant="primary"
                          size="sm"
                          className="w-full"
                          onClick={() => void handleAddField(close)}
                        >
                          <Plus size={12} /> 添加字段
                        </Button>
                      </div>
                    </div>
                  );
                }}
              />

              <Button
                variant="primary"
                size="sm"
                leftIcon={<Plus size={13} />}
                onClick={() => void handleCreateRow()}
              >
                新建记录
              </Button>
            </div>
          </div>

          {/* =============================================================== */}
          {/* VIEW 1: TABLE VIEW                                              */}
          {/* =============================================================== */}
          {currentViewType === "timeline" && (
            <Timeline fields={data.fields} rows={filteredRows} config={viewConfig} update={saveViewConfig} open={handleOpenRowPage} />
          )}
          {currentViewType === "table" && (
            <div className="cn-database-grid overflow-x-auto rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)]">
              <table className="w-full border-collapse text-left text-[13px] md:text-xs">
                <thead>
                  <tr className="border-b border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] text-[var(--cn-text-secondary)]">
                    {visibleFields.map((field) => (
                      <th
                        key={field.id}
                        data-field={field.field_type}
                        style={{ "--field-width": `${Math.max(96, field.width || 140)}px` } as React.CSSProperties}
                        className="border-r border-[var(--cn-border)] px-2.5 py-2 font-medium last:border-r-0 md:min-w-[var(--field-width)]"
                      >
                        <div className="flex items-center gap-1.5">
                          <span className="text-[11px] opacity-70">
                            {FIELD_TYPE_META[field.field_type]?.icon}
                          </span>
                          <span className="truncate">{field.name}</span>
                        </div>
                      </th>
                    ))}
                    <th className="w-10 px-2 py-2 text-center whitespace-nowrap text-[var(--cn-text-muted)]">操作</th>
                  </tr>
                </thead>
                <tbody>
                  {filteredRows.length === 0 ? (
                    <tr>
                      <td
                        colSpan={visibleFields.length + 1}
                        className="px-4 py-8 text-center text-xs text-[var(--cn-text-muted)]"
                      >
                        暂无匹配记录，点击「新建记录」添加一行。
                      </td>
                    </tr>
                  ) : (
                    filteredRows.map((row) => {
                      const vals = parseRowValues(row);
                      return (
                        <tr
                          key={row.id}
                          className="group border-b border-[var(--cn-border)] transition-colors hover:bg-[var(--cn-bg-subtle)]"
                        >
                          {visibleFields.map((field) => (
                            <td
                              key={field.id}
                              className="border-r border-[var(--cn-border)] px-2 py-1.5 align-middle last:border-r-0"
                            >
                              <DatabaseCell
                                tables={tables}
                                row={row}
                                field={field}
                                value={vals[field.id]}
                                autoIdPrefix={data.database.auto_id_prefix}
                                compact={inline}
                                onChangeValue={(v) => handleUpdateRowCell(row, field.id, v)}
                                onChangeTitle={(t) => handleUpdateRowMeta(row, { title: t })}
                                onChangeIcon={(ic) => void handleUpdateRowMeta(row, { icon: ic })}
                                onOpenRowPage={handleOpenRowPage}
                                onAddSelectOption={handleAddSelectOption}
                              />
                            </td>
                          ))}
                          <td className="px-1.5 py-1.5 text-center">
                            <button
                              type="button"
                              title="删除记录"
                              onClick={() => void handleDeleteRow(row)}
                              className="rounded p-2.5 text-[var(--cn-text-muted)] transition-opacity hover:bg-[var(--cn-danger-soft)] hover:text-[var(--cn-danger)] md:p-1 md:opacity-0 md:group-hover:opacity-100"
                            >
                              <Trash2 size={12} />
                            </button>
                          </td>
                        </tr>
                      );
                    })
                  )}
                </tbody>
                {/* Column Aggregation Footer */}
                <tfoot>
                  <tr className="border-t border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] text-[11px] text-[var(--cn-text-muted)]">
                    {visibleFields.map((field, idx) => {
                      const agg: AggregationType =
                        viewConfig.aggregations?.[field.id] ?? (idx === 0 ? "count" : "none");
                      const summary = computeColumnAggregation(filteredRows, field, agg);
                      return (
                        <td
                          key={field.id}
                          className="border-r border-[var(--cn-border)] px-2 py-1.5 last:border-r-0"
                        >
                          <select
                            aria-label={`列统计 ${field.name}`}
                            value={agg}
                            onChange={(e) =>
                              void saveViewConfig({
                                aggregations: {
                                  ...(viewConfig.aggregations ?? {}),
                                  [field.id]: e.target.value as AggregationType,
                                },
                              })
                            }
                            className="w-full cursor-pointer border-0 bg-transparent text-[11px] text-[var(--cn-text-muted)] outline-none hover:text-[var(--cn-text-primary)]"
                          >
                            {AGGREGATION_OPTIONS.map((opt) => (
                              <option key={opt.value} value={opt.value}>
                                {opt.value === agg && summary ? summary : opt.label}
                              </option>
                            ))}
                          </select>
                        </td>
                      );
                    })}
                    <td />
                  </tr>
                </tfoot>
              </table>
              <button
                type="button"
                onClick={() => void handleCreateRow()}
                className="flex w-full items-center gap-1.5 border-t border-[var(--cn-border)] px-3 py-2 text-xs text-[var(--cn-text-muted)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
              >
                <Plus size={13} /> 新建记录
              </button>
            </div>
          )}

          {/* =============================================================== */}
          {/* VIEW 2: BOARD (KANBAN) VIEW                                     */}
          {/* =============================================================== */}
          {currentViewType === "board" && (
            <div className="space-y-2">
              {selectFields.length > 1 && (
                <div className="flex items-center gap-2 text-xs text-[var(--cn-text-muted)]">
                  <span>分组依据：</span>
                  <select
                    value={boardGroupField?.id ?? ""}
                    onChange={(e) => void saveViewConfig({ groupByFieldId: e.target.value })}
                    className="h-7 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 text-xs text-[var(--cn-text-primary)]"
                  >
                    {selectFields.map((sf) => (
                      <option key={sf.id} value={sf.id}>
                        {sf.name}
                      </option>
                    ))}
                  </select>
                </div>
              )}

              {!boardGroupField ? (
                <div className="rounded-xl border border-dashed border-[var(--cn-border)] p-8 text-center text-xs text-[var(--cn-text-muted)]">
                  看板视图需要至少一个「单选」字段作为分组列，请在上方「字段」菜单中添加单选字段。
                </div>
              ) : (
                <div className="flex gap-3 overflow-x-auto pb-2">
                  {[
                    ...parseSelectOptions(boardGroupField),
                    { id: "__uncategorized__", label: "未分组", color: "gray" },
                  ].map((col) => {
                    const st = getSelectColorStyle(col.color);
                    const colRows = filteredRows.filter((row) => {
                      const val = parseRowValues(row)[boardGroupField.id];
                      if (col.id === "__uncategorized__") return !val;
                      return String(val ?? "") === col.id;
                    });

                    return (
                      <div
                        key={col.id}
                        onDragOver={(e) => e.preventDefault()}
                        onDrop={(e) => {
                          e.preventDefault();
                          const rid = draggingRowId || e.dataTransfer.getData("text/plain");
                          setDraggingRowId(null);
                          if (!rid) return;
                          const row = data.rows.find((r) => r.id === rid);
                          if (!row) return;
                          const targetVal = col.id === "__uncategorized__" ? null : col.id;
                          void handleUpdateRowCell(row, boardGroupField.id, targetVal);
                        }}
                        className="flex w-64 shrink-0 flex-col rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-2.5"
                      >
                        <div className="mb-2.5 flex items-center justify-between">
                          <span
                            className="inline-flex items-center rounded-full px-2.5 py-0.5 text-xs font-medium"
                            style={{ background: st.bg, color: st.fg }}
                          >
                            {col.label}
                          </span>
                          <span className="text-[11px] text-[var(--cn-text-muted)]">
                            {colRows.length}
                          </span>
                        </div>

                        <div className="flex-1 space-y-2">
                          {colRows.map((row) => {
                            const vals = parseRowValues(row);
                            const previewFields = visibleFields
                              .filter(
                                (f) =>
                                  f.field_type !== "title" &&
                                  f.id !== boardGroupField.id &&
                                  vals[f.id] !== undefined &&
                                  vals[f.id] !== null &&
                                  vals[f.id] !== "",
                              )
                              .slice(0, 3);
                            return (
                              <div
                                key={row.id}
                                draggable
                                onDragStart={(e) => {
                                  setDraggingRowId(row.id);
                                  e.dataTransfer.setData("text/plain", row.id);
                                }}
                                onClick={() => handleOpenRowPage(row.page_id, row.title, row.icon)}
                                className="cursor-pointer rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-2.5 shadow-xs transition-all hover:border-[var(--cn-accent)]"
                              >
                                <div className="flex items-start gap-1.5 text-xs font-medium text-[var(--cn-text-primary)]">
                                  <span>{row.icon || "📄"}</span>
                                  <span className="line-clamp-2">{row.title}</span>
                                </div>
                                {previewFields.length > 0 && (
                                  <div className="mt-2 flex flex-wrap gap-1">
                                    {previewFields.map((pf) => (
                                      <div
                                        key={pf.id}
                                        onClick={(e) => e.stopPropagation()}
                                        className="max-w-full"
                                      >
                                        <DatabaseCell
                                          tables={tables}
                                          row={row}
                                          field={pf}
                                          value={vals[pf.id]}
                                          autoIdPrefix={data.database.auto_id_prefix}
                                          compact
                                          onChangeValue={(v) =>
                                            handleUpdateRowCell(row, pf.id, v)
                                          }
                                        />
                                      </div>
                                    ))}
                                  </div>
                                )}
                              </div>
                            );
                          })}
                        </div>

                        <button
                          type="button"
                          onClick={() =>
                            void handleCreateRow(
                              col.id === "__uncategorized__"
                                ? undefined
                                : { [boardGroupField.id]: col.id },
                            )
                          }
                          className="mt-2 flex w-full items-center justify-center gap-1 rounded-md py-1.5 text-xs text-[var(--cn-text-muted)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
                        >
                          <Plus size={12} /> 新建卡片
                        </button>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          {/* =============================================================== */}
          {/* VIEW 3: CALENDAR VIEW                                           */}
          {/* =============================================================== */}
          {currentViewType === "calendar" && (
            <div className="space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() =>
                      setCalendarMonth((m) =>
                        m.month === 0
                          ? { year: m.year - 1, month: 11 }
                          : { year: m.year, month: m.month - 1 },
                      )
                    }
                  >
                    <ChevronLeft size={14} />
                  </Button>
                  <span className="text-sm font-semibold text-[var(--cn-text-primary)]">
                    {calendarMonth.year} 年 {calendarMonth.month + 1} 月
                  </span>
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() =>
                      setCalendarMonth((m) =>
                        m.month === 11
                          ? { year: m.year + 1, month: 0 }
                          : { year: m.year, month: m.month + 1 },
                      )
                    }
                  >
                    <ChevronRight size={14} />
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => {
                      const now = new Date();
                      setCalendarMonth({ year: now.getFullYear(), month: now.getMonth() });
                    }}
                  >
                    今天
                  </Button>
                </div>

                {dateFields.length > 0 && (
                  <div className="flex items-center gap-1.5 text-xs text-[var(--cn-text-muted)]">
                    <span>日期字段：</span>
                    <select
                      value={calendarDateField?.id ?? ""}
                      onChange={(e) => void saveViewConfig({ dateFieldId: e.target.value })}
                      className="h-7 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 text-xs"
                    >
                      {dateFields.map((df) => (
                        <option key={df.id} value={df.id}>
                          {df.name}
                        </option>
                      ))}
                    </select>
                  </div>
                )}
              </div>

              {!calendarDateField ? (
                <div className="rounded-xl border border-dashed border-[var(--cn-border)] p-8 text-center text-xs text-[var(--cn-text-muted)]">
                  日历视图需要至少一个「日期」字段，请在上方「字段」菜单中添加日期字段。
                </div>
              ) : (
                <div className="overflow-hidden rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)]">
                  <div className="grid grid-cols-7 border-b border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] text-center text-[11px] font-medium text-[var(--cn-text-muted)]">
                    {["日", "一", "二", "三", "四", "五", "六"].map((w) => (
                      <div key={w} className="py-1.5">
                        周{w}
                      </div>
                    ))}
                  </div>
                  <div className="grid grid-cols-7">
                    {(() => {
                      const firstDay = new Date(calendarMonth.year, calendarMonth.month, 1);
                      const startWeekday = firstDay.getDay();
                      const daysInMonth = new Date(
                        calendarMonth.year,
                        calendarMonth.month + 1,
                        0,
                      ).getDate();
                      const totalCells = Math.ceil((startWeekday + daysInMonth) / 7) * 7;
                      const pad = (n: number) => String(n).padStart(2, "0");
                      const todayStr = new Date().toISOString().slice(0, 10);

                      return Array.from({ length: totalCells }, (_, idx) => {
                        const dayNum = idx - startWeekday + 1;
                        const inMonth = dayNum >= 1 && dayNum <= daysInMonth;
                        const dateStr = inMonth
                          ? `${calendarMonth.year}-${pad(calendarMonth.month + 1)}-${pad(dayNum)}`
                          : "";
                        const dayRows = inMonth
                          ? filteredRows.filter((r) => {
                              const raw = parseRowValues(r)[calendarDateField.id];
                              return typeof raw === "string" && raw.slice(0, 10) === dateStr;
                            })
                          : [];

                        return (
                          <div
                            key={idx}
                            className={`group min-h-16 border-r border-b border-[var(--cn-border)] p-0.5 md:min-h-[88px] md:p-1.5 ${
                              inMonth ? "" : "bg-[var(--cn-bg-subtle)] opacity-40"
                            }`}
                          >
                            {inMonth && (
                              <>
                                <div className="mb-1 flex items-center justify-between">
                                  <span
                                    className={`inline-flex h-5 w-5 items-center justify-center rounded-full text-[11px] ${
                                      dateStr === todayStr
                                        ? "bg-[var(--cn-accent)] font-bold text-white"
                                        : "text-[var(--cn-text-muted)]"
                                    }`}
                                  >
                                    {dayNum}
                                  </span>
                                  <button
                                    type="button"
                                    title={`在 ${dateStr} 新建记录`}
                                    onClick={() =>
                                      void handleCreateRow({ [calendarDateField.id]: dateStr })
                                    }
                                    className="rounded p-0.5 text-[var(--cn-text-muted)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-accent)] md:opacity-0 md:group-hover:opacity-100"
                                  >
                                    <Plus size={11} />
                                  </button>
                                </div>
                                <div className="space-y-1">
                                  {dayRows.map((row) => (
                                    <button
                                      key={row.id}
                                      type="button"
                                      onClick={() =>
                                        handleOpenRowPage(row.page_id, row.title, row.icon)
                                      }
                                      className="flex w-full items-center gap-1 truncate rounded bg-[var(--cn-accent-soft)] px-1.5 py-0.5 text-left text-[11px] font-medium text-[var(--cn-accent)] hover:opacity-85"
                                    >
                                      <span className="max-md:hidden">{row.icon || "📄"}</span>
                                      <span className="truncate">{row.title}</span>
                                    </button>
                                  ))}
                                </div>
                              </>
                            )}
                          </div>
                        );
                      });
                    })()}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* =============================================================== */}
          {/* VIEW 4: GALLERY VIEW                                            */}
          {/* =============================================================== */}
          {currentViewType === "gallery" && (
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
              {filteredRows.map((row) => {
                const vals = parseRowValues(row);
                const metaFields = visibleFields
                  .filter((f) => f.field_type !== "title")
                  .slice(0, 4);
                return (
                  <div
                    key={row.id}
                    onClick={() => handleOpenRowPage(row.page_id, row.title, row.icon)}
                    className="group cursor-pointer overflow-hidden rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] transition-all hover:border-[var(--cn-accent)] hover:shadow-sm"
                  >
                    <div className="flex h-20 items-center justify-center bg-[var(--cn-bg-elevated)] text-4xl">
                      {row.icon || "📄"}
                    </div>
                    <div className="space-y-2 p-3">
                      <div className="truncate text-sm font-semibold text-[var(--cn-text-primary)]">
                        {row.title}
                      </div>
                      <div className="space-y-1">
                        {metaFields.map((mf) => (
                          <div
                            key={mf.id}
                            onClick={(e) => e.stopPropagation()}
                            className="flex items-center justify-between gap-2 text-xs"
                          >
                            <span className="shrink-0 text-[11px] text-[var(--cn-text-muted)]">
                              {mf.name}
                            </span>
                            <div className="min-w-0 flex-1">
                              <DatabaseCell
                                tables={tables}
                                row={row}
                                field={mf}
                                value={vals[mf.id]}
                                autoIdPrefix={data.database.auto_id_prefix}
                                compact
                                onChangeValue={(v) => handleUpdateRowCell(row, mf.id, v)}
                              />
                            </div>
                          </div>
                        ))}
                      </div>
                    </div>
                  </div>
                );
              })}
              <button
                type="button"
                onClick={() => void handleCreateRow()}
                className="flex min-h-[168px] flex-col items-center justify-center gap-1.5 rounded-xl border border-dashed border-[var(--cn-border-strong)] text-xs text-[var(--cn-text-muted)] hover:border-[var(--cn-accent)] hover:text-[var(--cn-accent)]"
              >
                <Plus size={18} />
                <span>新建记录卡片</span>
              </button>
            </div>
          )}

          {/* =============================================================== */}
          {/* VIEW 5: LIST VIEW                                               */}
          {/* =============================================================== */}
          {currentViewType === "list" && (
            <div className="divide-y divide-[var(--cn-border)] rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)]">
              {filteredRows.map((row) => {
                const vals = parseRowValues(row);
                const inlineFields = visibleFields
                  .filter((f) => f.field_type !== "title")
                  .slice(0, 3);
                return (
                  <div
                    key={row.id}
                    onClick={() => handleOpenRowPage(row.page_id, row.title, row.icon)}
                    className="flex cursor-pointer justify-between gap-1 px-3.5 py-2.5 hover:bg-[var(--cn-bg-subtle)] max-md:flex-col md:items-center md:gap-3"
                  >
                    <div className="flex min-w-0 items-center gap-2">
                      <span className="text-base">{row.icon || "📄"}</span>
                      <span className="truncate text-sm font-medium text-[var(--cn-text-primary)] md:text-xs">
                        {row.title}
                      </span>
                    </div>
                    <div
                      className="flex shrink-0 flex-wrap items-center gap-2 md:flex-nowrap"
                      onClick={(e) => e.stopPropagation()}
                    >
                      {inlineFields.map((f) => (
                        <div key={f.id} className="max-w-[140px]">
                          <DatabaseCell
                            tables={tables}
                            row={row}
                            field={f}
                            value={vals[f.id]}
                            autoIdPrefix={data.database.auto_id_prefix}
                            compact
                            onChangeValue={(v) => handleUpdateRowCell(row, f.id, v)}
                          />
                        </div>
                      ))}
                    </div>
                  </div>
                );
              })}
              <button
                type="button"
                onClick={() => void handleCreateRow()}
                className="flex w-full items-center gap-1.5 px-3.5 py-2 text-xs text-[var(--cn-text-muted)] hover:bg-[var(--cn-bg-hover)] hover:text-[var(--cn-text-primary)]"
              >
                <Plus size={13} /> 新建记录
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
