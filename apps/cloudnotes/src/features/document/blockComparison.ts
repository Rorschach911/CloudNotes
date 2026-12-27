import type { BlockMutation, BlockRecord } from "@cloudnotes/shared-types";
import { generateOrderKeyBetween } from "@cloudnotes/editor";

export type Choice = "local" | "remote" | "both";
export type VersionMap = Record<string, string | null>;

export function snapshotChanges(current: BlockRecord[], snapshot: BlockRecord[]): BlockMutation[] {
  const existing = new Map(current.map(b => [b.id, b]));
  const changes: BlockMutation[] = [];
  for (const b of snapshot) {
    const old = existing.get(b.id);
    existing.delete(b.id);
    const { id, parent_id, order_key, block_type, props_json, content_json, plain_text } = b;
    if (!old || old.props_json !== props_json || old.content_json !== content_json ||
        old.plain_text !== plain_text || old.block_type !== block_type) {
      changes.push({ kind: "upsert_block", id, parent_id, order_key, block_type, props_json, content_json, plain_text });
    } else if (old.parent_id !== parent_id || old.order_key !== order_key) {
      changes.push({ kind: "move_block", id, new_parent_id: parent_id, new_order_key: order_key });
    }
  }
  for (const id of existing.keys()) changes.push({ kind: "delete_block", id });
  return changes;
}

export function isConflict(m: BlockMutation, b: BlockRecord | undefined, expected: VersionMap) {
  if (m.kind === "delete_block" && !b) return false;
  return (b?.hlc ?? null) !== expected[m.id] || (!b && m.kind === "move_block");
}

export function mergeMutations(
  changes: BlockMutation[], current: BlockRecord[], expected: VersionMap,
  choices: Record<string, Choice>, createId: () => string,
) {
  const blocks = new Map(current.map(b => [b.id, b]));
  const mutations: BlockMutation[] = [];
  const versions = new Map<string, string | null>();
  for (const m of changes) {
    const b = blocks.get(m.id);
    const choice = isConflict(m, b, expected) ? choices[m.id] : "local";
    if (!choice) throw new Error("请为每处冲突选择保留的版本。");
    if (choice === "remote" || (!b && m.kind === "delete_block")) {
      if (b) versions.set(m.id, b.hlc);
      continue;
    }
    versions.set(m.id, b?.hlc ?? null);
    if (choice === "both" && m.kind === "upsert_block" && b) {
      const next = current.find(x => x.parent_id === b.parent_id && x.order_key > b.order_key);
      const id = createId();
      versions.set(id, null);
      mutations.push({ ...m, id, parent_id: b.parent_id, order_key: generateOrderKeyBetween(b.order_key, next?.order_key) });
    } else {
      mutations.push(m);
    }
  }
  return { mutations, expected_hlcs: Object.fromEntries(versions) };
}

// Recovery metadata lives inside the encrypted warning. Only allow restoring
// the exact block this warning references, never a different page or ID.
export function conflictSource(copy: BlockRecord, originalId: string): BlockMutation {
  const props = JSON.parse(copy.props_json);
  const source = props?.sourceBlock as BlockRecord | undefined;
  if (!source || copy.block_type !== "callout" || props.conflictOf !== originalId ||
      source.id !== originalId || source.page_id !== copy.page_id || source.hlc !== props.sourceHlc ||
      source.is_deleted || copy.id === originalId) {
    throw new Error("此副本缺少原始格式，请打开冲突块手动整理。");
  }
  const { id, parent_id, order_key, block_type, plain_text, props_json, content_json } = source;
  return { kind: "upsert_block", id, parent_id, order_key, block_type, plain_text, props_json, content_json };
}

// Preserve children added on another device when a parent was removed. Only
// return the necessary adjustments, for explicit approval in the merge dialog.
export function repairOrphans(current: BlockRecord[], mutations: BlockMutation[]) {
  const parents = new Map(current.map(b => [b.id, b.parent_id]));
  const changed = new Map(mutations.map(m => [m.id, m]));
  const removed = new Set<string>();
  for (const m of mutations) {
    if (m.kind === "delete_block") { parents.delete(m.id); removed.add(m.id); }
    else parents.set(m.id, m.kind === "upsert_block" ? m.parent_id : m.new_parent_id);
  }
  const promote = new Set<string>();
  for (const [id, parent] of parents) {
    if (parent && !parents.has(parent) && (changed.has(id) || removed.has(parent))) promote.add(id);
  }
  const fix = mutations.map((m): BlockMutation => {
    if (!promote.has(m.id) || m.kind === "delete_block") return m;
    return m.kind === "upsert_block" ? { ...m, parent_id: null } : { ...m, new_parent_id: null };
  });
  const versions: VersionMap = {};
  for (const b of current) {
    if (promote.has(b.id) && !changed.has(b.id)) {
      fix.push({ kind: "move_block", id: b.id, new_parent_id: null, new_order_key: b.order_key });
      versions[b.id] = b.hlc;
    }
  }
  return { mutations: fix, versions, count: promote.size };
}
