import type { DatabaseFieldDef, DatabaseRowItem } from "@cloudnotes/shared-types";
import React, { useState } from "react";
import { timelineRange } from "./computed";
import { parseRowValues, type ViewConfig } from "./databaseUtils";

interface Props {
  fields: DatabaseFieldDef[];
  rows: DatabaseRowItem[];
  config: ViewConfig;
  update: (patch: Partial<ViewConfig>) => Promise<void>;
  open: (id: string, title: string, icon: string | null) => void;
}

export function Timeline({ fields, rows, config, update, open }: Props) {
  const [date, setDate] = useState(() => new Date());
  const year = date.getFullYear();
  const month = date.getMonth();
  const dates = fields.filter((f) => f.field_type === "date");
  const start = dates.find((f) => f.id === config.dateFieldId) ?? dates[0];
  const end = dates.find((f) => f.id === config.endDateFieldId);
  if (!start) return <p className="py-8 text-center text-sm">请先添加日期字段。</p>;
  const days = new Date(year, month + 1, 0).getDate();
  const tracks = rows.flatMap((row) => {
    const values = parseRowValues(row);
    const range = timelineRange(values[start.id], end && values[end.id], year, month);
    return range ? [{ row, range }] : [];
  });
  const columns = { gridTemplateColumns: "160px repeat(" + days + ", minmax(25px, 1fr))" };
  const control = "rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 py-1";
  return <section className="space-y-3 text-xs">
    <div className="flex flex-wrap items-center gap-2">
      <button type="button" className={control} aria-label="上月" onClick={() => setDate(new Date(year, month - 1, 1))}>‹</button>
      <strong>{year} 年 {month + 1} 月</strong>
      <button type="button" className={control} aria-label="下月" onClick={() => setDate(new Date(year, month + 1, 1))}>›</button>
      <button type="button" className={control} onClick={() => setDate(new Date())}>今天</button>
      <label>开始 <select className={control} value={start.id} onChange={(e) => void update({ dateFieldId: e.target.value })}>
        {dates.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
      </select></label>
      <label>结束 <select className={control} value={end?.id ?? ""} onChange={(e) => void update({ endDateFieldId: e.target.value || null })}>
        <option value="">同一天</option>
        {dates.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
      </select></label>
    </div>
    <div className="overflow-auto rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)]">
      <div style={{ minWidth: 160 + days * 25 }}>
        <div className="grid items-center bg-[var(--cn-bg-elevated)] py-2 text-center text-[var(--cn-text-muted)]" style={columns}>
          <span>本月 {tracks.length} 条记录</span>
          {Array.from({ length: days }, (_, index) => {
            const day = new Date(year, month, index + 1);
            return <span key={index} className={day.toDateString() === new Date().toDateString()
              ? "font-bold text-[var(--cn-accent)]" : ""}>{index + 1}</span>;
          })}
        </div>
        {tracks.map(({ row, range }) => <button type="button" key={row.id}
          className="grid w-full items-center border-t border-[var(--cn-border)] py-1.5 text-left hover:bg-[var(--cn-bg-hover)]"
          onClick={() => open(row.page_id, row.title, row.icon)} style={columns}>
          <span className="sticky left-0 truncate bg-[var(--cn-bg-surface)] px-3">{row.icon} {row.title}</span>
          <span className="mx-px h-5 rounded-md bg-[var(--cn-accent)]"
            title={row.title} style={{ gridColumn: (range.offset + 2) + " / span " + range.span }} />
        </button>)}
      </div>
      {!tracks.length && <p className="py-8 text-center text-[var(--cn-text-muted)]">本月没有日期有效的记录。</p>}
    </div>
  </section>;
}
