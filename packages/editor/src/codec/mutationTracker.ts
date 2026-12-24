import type { BlockMutation, BlockRecord } from "@cloudnotes/shared-types";
import type { JSONContent } from "@tiptap/react";
import {
  blockRecordsToSnapshotMap,
  tiptapDocToSnapshots,
  type BlockSnapshot,
} from "./blockCodec";

/**
 * Computes minimal incremental `BlockMutation[]` between a previous snapshot map
 * and the current flattened block snapshots.
 *
 * - Brand new block -> `upsert_block`
 * - Changed block_type / props_json / content_json / plain_text -> `upsert_block`
 * - Only parent_id or order_key changed -> `move_block`
 * - Removed block -> `delete_block`
 */
export function diffBlockSnapshots(
  prevMap: Map<string, BlockSnapshot>,
  nextList: BlockSnapshot[],
): BlockMutation[] {
  const mutations: BlockMutation[] = [];
  const nextIds = new Set<string>();

  // 1. Upserts and moves (parent-first order because `nextList` is pre-order flattened)
  for (const next of nextList) {
    nextIds.add(next.id);
    const prev = prevMap.get(next.id);

    if (!prev) {
      mutations.push({
        kind: "upsert_block",
        id: next.id,
        parent_id: next.parent_id,
        order_key: next.order_key,
        block_type: next.block_type,
        props_json: next.props_json,
        content_json: next.content_json,
        plain_text: next.plain_text,
      });
      continue;
    }

    const contentChanged =
      prev.block_type !== next.block_type ||
      prev.props_json !== next.props_json ||
      prev.content_json !== next.content_json ||
      prev.plain_text !== next.plain_text;

    const positionChanged =
      prev.parent_id !== next.parent_id || prev.order_key !== next.order_key;

    if (contentChanged) {
      mutations.push({
        kind: "upsert_block",
        id: next.id,
        parent_id: next.parent_id,
        order_key: next.order_key,
        block_type: next.block_type,
        props_json: next.props_json,
        content_json: next.content_json,
        plain_text: next.plain_text,
      });
    } else if (positionChanged) {
      mutations.push({
        kind: "move_block",
        id: next.id,
        new_parent_id: next.parent_id,
        new_order_key: next.order_key,
      });
    }
  }

  // 2. Deletes (reverse order so children are deleted cleanly)
  for (const prevId of prevMap.keys()) {
    if (!nextIds.has(prevId)) {
      mutations.push({
        kind: "delete_block",
        id: prevId,
      });
    }
  }

  return mutations;
}

export interface MutationFlushQueueOptions {
  debounceMs?: number;
  onMutations: (mutations: BlockMutation[]) => Promise<void> | void;
}

/**
 * Manages 300ms debounced incremental mutation flushing PLUS synchronous imperative `flushNow()`
 * for tab switches, `visibilitychange`, window blur, and PIN lock transitions.
 */
export class MutationFlushQueue {
  private prevSnapshots: Map<string, BlockSnapshot>;
  private pendingDoc: JSONContent | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private inFlight: Promise<void> = Promise.resolve();
  private readonly debounceMs: number;
  private onMutations: (mutations: BlockMutation[]) => Promise<void> | void;

  constructor(initialBlocks: BlockRecord[], options: MutationFlushQueueOptions) {
    this.prevSnapshots = blockRecordsToSnapshotMap(initialBlocks);
    this.debounceMs = options.debounceMs ?? 300;
    this.onMutations = options.onMutations;
  }

  public setCallback(onMutations: (mutations: BlockMutation[]) => Promise<void> | void): void {
    this.onMutations = onMutations;
  }

  public reset(blocks: BlockRecord[], syncedDoc?: JSONContent): void {
    this.cancelTimer();
    this.pendingDoc = null;
    if (syncedDoc) {
      const normalized = tiptapDocToSnapshots(syncedDoc, blockRecordsToSnapshotMap(blocks));
      this.prevSnapshots = new Map(normalized.map((s) => [s.id, s]));
    } else {
      this.prevSnapshots = blockRecordsToSnapshotMap(blocks);
    }
  }

  public schedule(doc: JSONContent): void {
    this.pendingDoc = doc;
    this.cancelTimer();
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.flushNow();
    }, this.debounceMs);
  }

  public hasPending(): boolean {
    return this.pendingDoc !== null;
  }

  /**
   * Immediately flushes any pending document edits without waiting for the debounce timer.
   */
  public flushNow(overrideDoc?: JSONContent): Promise<void> {
    this.cancelTimer();
    const docToFlush = overrideDoc ?? this.pendingDoc;
    this.pendingDoc = null;

    if (!docToFlush) {
      return this.inFlight;
    }

    const nextList = tiptapDocToSnapshots(docToFlush, this.prevSnapshots);
    const mutations = diffBlockSnapshots(this.prevSnapshots, nextList);

    if (mutations.length === 0) {
      return this.inFlight;
    }

    // Optimistically advance baseline snapshot before async IPC completes so rapid follow-up edits diff cleanly
    this.prevSnapshots = new Map(nextList.map((s) => [s.id, s]));

    const run = async () => {
      await this.onMutations(mutations);
    };

    this.inFlight = this.inFlight.then(run, run);
    return this.inFlight;
  }

  public dispose(): void {
    this.cancelTimer();
    this.pendingDoc = null;
  }

  private cancelTimer(): void {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
  }
}
