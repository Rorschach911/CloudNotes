import React, { useEffect, useState } from "react";
import type { BlockMutation, BlockRecord } from "@cloudnotes/shared-types";
import { Button, Modal } from "@cloudnotes/ui";
import { applyCheckedBlockMutations, formatAppError, getPageBlocks, parseAppError } from "@/lib/ipc";
import { emitPageBlocksSynced } from "@/lib/editorRegistry";
import { isConflict, mergeMutations, repairOrphans, type Choice, type VersionMap } from "./blockComparison";

interface Props {
  workspaceId: string;
  pageId: string;
  mutations: BlockMutation[];
  expectedHlcs: VersionMap;
  warning?: Pick<BlockRecord, "id" | "hlc">;
  onClose: () => void;
  onResolved: () => void;
}

function describe(block: BlockRecord | BlockMutation | undefined) {
  if (!block) return "此块不存在";
  if ("kind" in block) {
    if (block.kind === "delete_block") return "删除此块";
    if (block.kind === "move_block") return "移动至 " + (block.new_parent_id ?? "页面顶层") + " · " + block.new_order_key;
  }
  return block.plain_text || "[" + block.block_type + "]";
}

export function BlockDiff({ current, change, incoming }: {
  current?: BlockRecord; change: BlockMutation; incoming: string;
}) {
  const details = current && change.kind === "upsert_block" && current.plain_text === change.plain_text;
  return <div className="grid gap-2 sm:grid-cols-2">
    {([["当前版本", current], [incoming, change]] as const).map(([label, value]) =>
      <div key={label} className="min-w-0 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-sidebar)] p-3 text-sm">
        <div className="mb-1 text-xs font-medium text-[var(--cn-text-muted)]">{label}</div>
        <div className="whitespace-pre-wrap break-words">{describe(value)}</div>
        {details && value && "props_json" in value && <pre className="mt-1 whitespace-pre-wrap break-all text-xs">
          {value.block_type + " · " + value.order_key + "\n" + value.props_json + "\n" + value.content_json}
        </pre>}
      </div>)}
  </div>;
}

export function BlockConflictDialog({ workspaceId, pageId, mutations, expectedHlcs, warning, onClose, onResolved }: Props) {
  const [current, setCurrent] = useState<BlockRecord[] | null>(null);
  const [choices, setChoices] = useState<Record<string, Choice>>({});
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [refresh, setRefresh] = useState(0);
  useEffect(() => {
    let live = true;
    setCurrent(null);
    setChoices({});
    void getPageBlocks(workspaceId, pageId).then(res => {
      if (live) setCurrent(res.blocks);
    }, err => { if (live) setError(formatAppError(err)); });
    return () => { live = false; };
  }, [workspaceId, pageId, refresh]);

  const blocks = new Map(current?.map(b => [b.id, b]));
  const conflicts = mutations.filter(m => isConflict(m, blocks.get(m.id), expectedHlcs));
  const finish = async () => {
    if (!current || busy) return;
    setBusy(true);
    setError("");
    try {
      const patch = mergeMutations(mutations, current, expectedHlcs, choices, () =>
        Array.from(crypto.getRandomValues(new Uint8Array(16)), n => n.toString(16).padStart(2, "0")).join(""));
      if (warning) {
        const copy = blocks.get(warning.id);
        if (copy?.hlc !== warning.hlc || current.some(b => b.parent_id === warning.id)) {
          throw new Error("冲突块已被修改，请打开页面检查内容，再手动整理。");
        }
        patch.mutations.push({ kind: "delete_block", id: warning.id });
        patch.expected_hlcs[warning.id] = warning.hlc;
      }
      const repair = repairOrphans(current, patch.mutations);
      if (repair.count > 0) {
        if (!window.confirm("有 " + repair.count + " 个块的父级已删除。将它们保留在页面顶层并合并？")) return;
        patch.mutations = repair.mutations;
        Object.assign(patch.expected_hlcs, repair.versions);
      }
      if (patch.mutations.length) {
        const res = await applyCheckedBlockMutations({
          workspace_id: workspaceId, page_id: pageId, ...patch, resolving_conflict: true,
        });
        emitPageBlocksSynced({ workspace_id: workspaceId, page_id: pageId, updated_block_ids: res.updated_block_ids,
          hlc: res.latest_hlc, source: "merge" });
      }
      onResolved();
    } catch (err) {
      if (parseAppError(err)?.code === "BlockConflict") setRefresh(n => n + 1);
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  };
  return <Modal open title="比较并合并更改" size="lg" closeOnBackdrop={false} onClose={() => { if (!busy) onClose(); }}
    footer={<>
      <Button variant="secondary" disabled={busy} onClick={onClose}>稍后处理</Button>
      <Button variant="primary" loading={busy} disabled={!current || conflicts.some(m => !choices[m.id])} onClick={() => void finish()}>确认合并</Button>
    </>}>
    {error && <div role="alert" className="mb-2 text-sm text-[var(--cn-danger)]">{error}
      {!current && <Button onClick={() => { setError(""); setRefresh(n => n + 1); }}>重新读取</Button>}
    </div>}
    {!current && !error && "正在读取最新版本…"}
    {current && <div className="space-y-4">
      <p className="text-sm">有 {conflicts.length} 处需要选择。其余 {mutations.length - conflicts.length} 处将自动合并。写入前会保留当前版本快照。</p>
      {warning && <p className="text-xs">确认后将移除页面里的冲突提示块，保留你选择的正文。</p>}
      {mutations.map(m => {
        const b = blocks.get(m.id);
        return <div key={m.id} className="space-y-2">
          <BlockDiff current={b} change={m} incoming={warning ? "同步副本" : "我的修改"} />
          {isConflict(m, b, expectedHlcs) && <div className="flex flex-wrap gap-2">
            {([["remote", "保留当前版本"], ["local", warning ? "采用同步副本" : "采用我的修改"], ["both", "保留两份"]] as const).map(([key, title]) => {
              if (key === "both" && (!b || m.kind !== "upsert_block")) return null;
              if (key === "local" && !b && m.kind === "move_block") return null;
              return <Button key={key} size="sm" aria-pressed={choices[m.id] === key} disabled={busy}
                variant={choices[m.id] === key ? "primary" : "secondary"}
                onClick={() => setChoices(prev => ({ ...prev, [m.id]: key }))}>{title}</Button>;
            })}
          </div>}
        </div>;
      })}
    </div>}
  </Modal>;
}
