import React, { useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@cloudnotes/ui";
import type { PageNode, SearchHit } from "@cloudnotes/shared-types";
import { formatAppError, safeInvoke, searchWorkspace } from "@/lib/ipc";
import type { LibraryIndex } from "./library";

type Point = [number, number];
type Props = {
  workspaceId: string;
  index: LibraryIndex;
  onPosition: (id: string, point: Point) => void;
  pages: PageNode[];
  visit: (page: PageNode, block?: string | null) => void;
};
const modes = ["关系图谱", "思维导图", "大纲", "白板"] as const;
const W = 148;
const H = 40;

export function outline(pages: PageNode[], root: string) {
  const children = new Map<string, PageNode[]>();
  const ids = new Set(pages.map(p => p.id));
  const result: { page: PageNode; depth: number }[] = [];
  for (const page of pages) {
    const parent = page.parent_id && ids.has(page.parent_id) ? page.parent_id : "";
    const list = children.get(parent) ?? [];
    list.push(page);
    children.set(parent, list);
  }
  const seen = new Set<string>();
  const stack = (root ? pages.filter(p => p.id === root) : children.get("") ?? []).map(page => ({ page, depth: 0 })).reverse();
  while (stack.length) {
    const entry = stack.pop()!;
    if (seen.has(entry.page.id)) continue;
    seen.add(entry.page.id);
    result.push(entry);
    const list = children.get(entry.page.id) ?? [];
    for (let i = list.length - 1; i >= 0; i--) stack.push({ page: list[i], depth: entry.depth + 1 });
  }
  return result;
}

export function KnowledgeView({ workspaceId, pages, index, visit, onPosition }: Props) {
  const [mode, setMode] = useState<typeof modes[number]>("关系图谱");
  const [focus, setFocus] = useState("");
  const [positions, setPositions] = useState(index.positions);
  const [error, setError] = useState("");
  const [mentions, setMentions] = useState<SearchHit[]>([]);
  const [pending, setPending] = useState(false);
  const drag = useRef<{ id: string; x: number; y: number; base: Point } | null>(null);
  const [zoom, setZoom] = useState(1);
  const byId = useMemo(() => new Map(pages.map(p => [p.id,p])), [pages]);
  const selected = byId.get(focus);
  const tree = useMemo(() => outline(pages, focus), [pages,focus]);
  const hierarchical = mode === "思维导图" || mode === "大纲";
  const board = mode === "白板";
  const edges = useMemo(() => hierarchical
    ? tree.flatMap(({page}) => page.parent_id ? [[page.parent_id, page.id] as const] : [])
    : index.links.filter(([from,to]) => !focus || from === focus || to === focus), [tree, hierarchical, focus, index]);
  const display = useMemo(() => {
    if (hierarchical) return tree.map(t => t.page);
    if (!focus) return pages;
    const linked = new Set([focus, ...edges.flat()]);
    return pages.filter(p => linked.has(p.id)).sort((a,b) => Number(b.id === focus) - Number(a.id === focus));
  }, [pages, focus, hierarchical, tree, edges]);
  const locations = new Map<string, Point>();
  let width = 720;
  let height = 310;
  display.forEach((page, n) => {
    const ring = Math.floor(Math.sqrt(n / 6));
    const first = ring * ring * 6;
    const count = Math.min(display.length - first, 6 * (ring * 2 + 1));
    const angle = (n - first) * Math.PI * 2 / count;
    const radius = Math.ceil(Math.sqrt(display.length / 6)) * 200;
    const point: Point = hierarchical ? [20 + tree[n].depth * 190, 16 + n * 60]
      : board ? positions[page.id] ?? [20 + n % 4 * 176, 24 + Math.floor(n / 4) * 72]
      : [radius + Math.cos(angle) * (ring + 1) * 188, radius * .63 + Math.sin(angle) * (ring + 1) * 114];
    locations.set(page.id, point);
    width = Math.max(width, point[0] + W + 50);
    height = Math.max(height, point[1] + H + 50);
  });
  useEffect(() => {
    let live = true;
    setMentions([]);
    if (!selected?.title) return;
    const linked = new Set(index.links.filter(([,to]) => to === selected.id).map(([from]) => from));
    void searchWorkspace({ query: selected.title, scope: "content_only", workspace_ids: [workspaceId], limit: 200 })
      .then(results => {
        if (live) setMentions(results.filter(h => h.page_id !== selected.id && !linked.has(h.page_id)
          && h.snippet.toLowerCase().includes(selected.title.toLowerCase())));
      }, e => { if (live) setError(formatAppError(e)); });
    return () => { live = false; };
  }, [selected,workspaceId,index.links]);
  const savePoint = async (id: string, point: Point, original: Point) => {
    setPending(true);
    setError("");
    try {
      await safeInvoke("update_canvas_position", { workspaceId, pageId: id, x: point[0], y: point[1] });
      onPosition(id,point);
    } catch (e) {
      setPositions(prev => ({ ...prev, [id]: original }));
      setError(formatAppError(e));
    } finally { setPending(false); }
  };
  return <>
    <div className="mb-3 flex flex-wrap items-center gap-2 text-xs">
      {modes.map(m => <Button key={m} size="sm" variant={m === mode ? "secondary" : "ghost"} onClick={() => setMode(m)}>{m}</Button>)}
      <select aria-label="图谱中心" className="max-w-52 rounded border border-[var(--cn-border)] p-1" value={focus} onChange={e => setFocus(e.target.value)}>
        <option value="">全部页面</option>
        {pages.map(p => <option key={p.id} value={p.id}>{p.title}</option>)}
      </select>
      {mode !== "大纲" && <input aria-label="缩放" type="range" min=".25" step=".05" max="1.5" value={zoom} onChange={e => setZoom(Number(e.target.value))} />}
      <span>{display.length} 页</span>
    </div>
    {error && <p role="alert">{error}</p>}
    {mode === "大纲" ? tree.map(({page,depth}) =>
      <button key={page.id} className="block w-full truncate py-1 text-left text-sm hover:bg-[var(--cn-bg-hover)]"
        style={{ paddingLeft: depth * 20 }} onClick={() => visit(page)}>{page.icon || "•"} {page.title}</button>)
      : <div className="max-h-[48vh] overflow-auto rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-sidebar)]">
        <svg width={width * zoom} height={height * zoom} viewBox={"0 0 " + width + " " + height}>
          {edges.map(([from,to]) => {
            const a = locations.get(from), b = locations.get(to);
            if (!a || !b) return null;
            return <line key={from + "-" + to} x1={a[0]+W/2} y1={a[1]+H/2} x2={b[0]+W/2} y2={b[1]+H/2} stroke="var(--cn-accent)" opacity=".45" strokeWidth="1.4" />;
          })}
          {display.map(p => {
            const point = locations.get(p.id)!;
            return <g key={p.id} transform={"translate(" + point.join(" ") + ")"} role="button" tabIndex={0}
              aria-label={p.title} onKeyDown={e => { if (e.key === "Enter") visit(p); }}
              style={{ cursor: board ? "move" : "pointer", touchAction: board ? "none" : undefined }}
              onClick={() => { if (!board) visit(p); }}
              onPointerDown={e => {
                if (!board || pending || drag.current) return;
                e.currentTarget.setPointerCapture(e.pointerId);
                drag.current = { id: p.id, base: point, x: e.clientX, y: e.clientY };
              }}
              onPointerMove={e => {
                const d = drag.current;
                if (!d || d.id !== p.id) return;
                const clamp = (n: number) => Math.max(0, Math.min(100000, Math.round(n)));
                const pos: Point = [clamp(d.base[0] + (e.clientX-d.x)/zoom),clamp(d.base[1] + (e.clientY-d.y)/zoom)];
                setPositions(prev => ({ ...prev, [p.id]: pos }));
              }}
              onPointerCancel={() => {
                const d = drag.current;
                drag.current = null;
                if (d) setPositions(prev => ({ ...prev, [d.id]: d.base }));
              }}
              onPointerUp={e => {
                const d = drag.current;
                drag.current = null;
                if (!d || d.id !== p.id) return;
                if (Math.hypot(e.clientX - d.x,e.clientY - d.y) < 4) visit(p);
                else void savePoint(p.id, point, d.base);
              }}>
              <title>{p.title}</title>
              <rect rx={9} width={W} height={H} fill={focus === p.id ? "var(--cn-accent-soft)" : "var(--cn-bg-surface)"}
                stroke={focus === p.id ? "var(--cn-accent)" : "var(--cn-border)"} />
              <text x={W/2} y={25} textAnchor="middle" fill="var(--cn-text-primary)" fontSize="12" className="select-none">
                {Array.from(p.title).slice(0,10).join("")}{Array.from(p.title).length > 10 ? "…" : ""}
              </text>
            </g>;
          })}
        </svg>
      </div>}
    <p className="my-2 text-xs text-[var(--cn-text-muted)]">{board ? "拖动卡片调整布局，单击打开笔记。位置会随工作区同步。" : "选择一个页面可查看局部视图与未链接提及。"}</p>
    {selected && <div className="space-y-2 text-sm">
      <strong>未链接提及 · {mentions.length}</strong>
      {mentions.map(h => <button key={h.block_id} className="block w-full truncate text-left" onClick={() => {
        const p = byId.get(h.page_id); if (p) visit(p,h.block_id);
      }}>{h.title}　{h.snippet}</button>)}
    </div>}
  </>;
}
