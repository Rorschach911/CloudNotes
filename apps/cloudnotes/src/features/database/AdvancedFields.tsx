import type { DatabaseFieldDef, DatabaseFieldType, DatabaseFullData, DatabaseMeta, DatabaseRowItem } from "@cloudnotes/shared-types";
import { Button, Popover } from "@cloudnotes/ui";
import { Zap } from "lucide-react";
import React, { useEffect, useMemo, useState } from "react";
import { getDatabase, listDatabases } from "@/lib/ipc";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { bindFormula, operandFields, type RelatedTables } from "./computed";
import { parseFieldOptions, parseSelectOptions, type FieldOptions } from "./databaseUtils";

const control = "w-full rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 py-1.5 text-xs";

export function useRelatedTables(workspaceId: string, fields?: DatabaseFieldDef[], self?: DatabaseFullData | null) {
  const lastSync = useWorkspaceStore((s) => s.activeWorkspaceId === workspaceId ? s.remoteRevision : null);
  const key = JSON.stringify([...new Set(fields?.filter((f) => f.field_type === "relation")
    .map((f) => parseFieldOptions(f).targetDatabaseId)
    .filter((id) => id && id !== self?.database.id))]);
  const [loaded, setLoaded] = useState<{ workspace: string; tables: DatabaseFullData[] }>();
  useEffect(() => {
    let live = true;
    let request = 0;
    const ids: string[] = JSON.parse(key);
    const refresh = async () => {
      const seq = ++request;
      const all = await Promise.allSettled(ids.map((id) => getDatabase(workspaceId, id)));
      if (live && seq === request) setLoaded({
        workspace: workspaceId, tables: all.flatMap((r) => r.status === "fulfilled" ? [r.value] : []),
      });
    };
    void refresh();
    if (ids.length) window.addEventListener("focus", refresh);
    return () => { live = false; window.removeEventListener("focus", refresh); };
  }, [workspaceId, key, lastSync]);
  return useMemo(() => {
    const result = new Map<string, DatabaseFullData>();
    if (loaded?.workspace === workspaceId) for (const table of loaded.tables) result.set(table.database.id, table);
    if (self) result.set(self.database.id, self);
    return result;
  }, [loaded, self, workspaceId]);
}

export function buildFieldOptions(type: DatabaseFieldType, draft: FieldOptions, fields: DatabaseFieldDef[]) {
  if (type === "relation") {
    if (!draft.targetDatabaseId) throw new Error("请选择要关联的表。");
    return JSON.stringify({ targetDatabaseId: draft.targetDatabaseId });
  }
  if (type === "rollup") {
    if (!draft.relationFieldId || (draft.rollup && draft.rollup !== "count" && !draft.sourceFieldId)) {
      throw new Error("请选择关联字段和需要汇总的数字列。");
    }
    return JSON.stringify({ relationFieldId: draft.relationFieldId,
      sourceFieldId: draft.sourceFieldId, rollup: draft.rollup ?? "count" });
  }
  if (type === "formula") return JSON.stringify({ formula: bindFormula(draft.formula ?? "", fields) });
  return undefined;
}

export function AdvancedFields({ workspaceId, fields, type, options, setOptions, tables }: {
  workspaceId: string; fields: DatabaseFieldDef[]; type: DatabaseFieldType; options: FieldOptions;
  setOptions: (value: FieldOptions) => void; tables: RelatedTables;
}) {
  const [targets, setTargets] = useState<DatabaseMeta[]>([]);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (type !== "relation") return;
    let live = true;
    setFailed(false);
    void listDatabases(workspaceId).then((rows) => { if (live) setTargets(rows); })
      .catch(() => { if (live) setFailed(true); });
    return () => { live = false; };
  }, [workspaceId, type]);
  if (type === "relation") {
    return <select className={control} aria-label="关联表" value={options.targetDatabaseId ?? ""}
      onChange={(e) => setOptions({ targetDatabaseId: e.target.value })}>
      <option value="">{failed ? "无法读取工作区内的表" : "选择本工作区的表"}</option>
      {targets.map((target) => <option key={target.id} value={target.id}>{target.title}</option>)}
    </select>;
  }
  if (type === "rollup") {
    const relations = fields.filter((f) => f.field_type === "relation");
    const source = relations.find((f) => f.id === options.relationFieldId);
    const target = source && tables.get(parseFieldOptions(source).targetDatabaseId ?? "");
    return <>
      <select className={control} aria-label="关联字段" value={options.relationFieldId ?? ""}
        onChange={(e) => setOptions({ relationFieldId: e.target.value, rollup: "count" })}>
        <option value="">{relations.length ? "选择关联字段" : "请先添加关联记录字段"}</option>
        {relations.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
      </select>
      <select className={control} aria-label="汇总方式" value={options.rollup ?? "count"}
        onChange={(e) => setOptions({ ...options, rollup: e.target.value as FieldOptions["rollup"] })}>
        <option value="count">记录数</option><option value="sum">求和</option>
        <option value="avg">平均值</option><option value="min">最小值</option><option value="max">最大值</option>
      </select>
      {options.rollup && options.rollup !== "count" && <select aria-label="汇总数字列" className={control}
        value={options.sourceFieldId ?? ""} onChange={(e) => setOptions({ ...options, sourceFieldId: e.target.value })}>
        <option value="">选择关联表的数字列</option>
        {target?.fields.filter((f) => f.field_type === "number").map((f) =>
          <option key={f.id} value={f.id}>{f.name}</option>)}
      </select>}
    </>;
  }
  if (type !== "formula") return null;
  return <>
    <input placeholder="例如 [数值] * 0.8" aria-label="四则运算公式" className={control}
      value={options.formula ?? ""} maxLength={1024} onChange={(e) => setOptions({ formula: e.target.value })} />
    <div className="flex flex-wrap gap-1">
      {operandFields(fields).map((f) => <button type="button" key={f.id}
        className="rounded bg-[var(--cn-accent-soft)] px-1.5 py-1 text-[var(--cn-accent)]"
        onClick={() => setOptions({ formula: (options.formula ?? "") + "[" + f.name + "]" })}>{f.name}</button>)}
    </div>
    <span className="text-[11px] text-[var(--cn-text-muted)]">点字段插入，可用括号和 + − × ÷ 对应的键盘符号。</span>
  </>;
}

export function RelationCell({ rows, value, onChange }: {
  rows?: DatabaseRowItem[]; value: unknown; onChange: (ids: string[]) => void;
}) {
  const [query, setQuery] = useState("");
  const selected = Array.isArray(value) ? value.map(String) : [];
  const titles = selected.map((id) => rows?.find((r) => r.id === id)?.title || "关联已失效");
  if (!rows) return <span className="text-xs text-[var(--cn-text-muted)]">关联表不可用</span>;
  return <Popover trigger={<button type="button" className="block w-full truncate text-left text-xs text-[var(--cn-accent)]"
    title={titles.join("、")}>{titles.join("、") || "＋ 关联记录"}</button>}
    content={() => <div className="w-60 space-y-2 p-2 text-xs">
      <input className={control} placeholder="按名称查找记录" value={query} onChange={(e) => setQuery(e.target.value)} />
      <div className="max-h-52 overflow-auto">
        {rows.filter((row) => row.title.toLowerCase().includes(query.trim().toLowerCase())).map((row) =>
          <label key={row.id} className="flex items-center gap-2 rounded px-2 py-1.5 hover:bg-[var(--cn-bg-hover)]">
            <input type="checkbox" checked={selected.includes(row.id)}
              onChange={(e) => onChange(e.target.checked ? [...selected, row.id] : selected.filter((id) => id !== row.id))} />
            <span className="truncate">{row.title}</span>
          </label>)}
      </div>
      {!!selected.length && <button type="button" onClick={() => onChange([])}>清空关联</button>}
    </div>} />;
}

export function Automation({ fields, save }: {
  fields: DatabaseFieldDef[]; save: (field: DatabaseFieldDef, rule?: FieldOptions["automation"]) => Promise<void>;
}) {
  const checkboxes = fields.filter((f) => f.field_type === "checkbox");
  const selects = fields.filter((f) => f.field_type === "select");
  const [sourceId, setSourceId] = useState("");
  const source = checkboxes.find((f) => f.id === sourceId) ?? checkboxes[0];
  const [draft, setDraft] = useState<FieldOptions["automation"]>();
  const current = source && parseFieldOptions(source).automation;
  const rule = draft ?? current ?? { checked: true, targetFieldId: selects[0]?.id ?? "", value: "" };
  const target = selects.find((f) => f.id === rule.targetFieldId);
  const options = target ? parseSelectOptions(target) : [];
  return <Popover placement="bottom-end" trigger={
    <Button variant="ghost" size="sm" leftIcon={<Zap size={12} />}>自动化</Button>
  } content={(close) => {
    if (!source || !selects.length) return <p className="w-56 p-3 text-xs">请先添加复选框及单选字段。</p>;
    const commit = async (next?: FieldOptions["automation"]) => {
      await save(source, next);
      setDraft(undefined);
      close();
    };
    return <div className="w-64 space-y-2 p-3 text-xs">
      <strong>复选框变化时更新本行</strong>
      <select className={control} aria-label="触发字段" value={source.id}
        onChange={(e) => { setSourceId(e.target.value); setDraft(undefined); }}>
        {checkboxes.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
      </select>
      <select className={control} aria-label="触发条件" value={String(rule.checked)}
        onChange={(e) => setDraft({ ...rule, checked: e.target.value === "true" })}>
        <option value="true">勾选后</option><option value="false">取消勾选后</option>
      </select>
      <span>将单选字段设为</span>
      <select className={control} aria-label="目标字段" value={rule.targetFieldId}
        onChange={(e) => setDraft({ ...rule, targetFieldId: e.target.value, value: "" })}>
        {selects.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
      </select>
      <select className={control} aria-label="目标选项" value={rule.value}
        onChange={(e) => setDraft({ ...rule, value: e.target.value })}>
        <option value="">选择目标选项</option>
        {options.map((o) => <option key={o.id} value={o.id}>{o.label}</option>)}
      </select>
      <div className="flex justify-between">
        <Button size="sm" variant="primary" disabled={!options.some((o) => o.id === rule.value)}
          onClick={() => void commit(rule)}>保存规则</Button>
        {current && <Button size="sm" variant="ghost" onClick={() => void commit()}>删除规则</Button>}
      </div>
    </div>;
  }} />;
}
