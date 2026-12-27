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
  uncertain: ReadonlySet<string> = new Set(),
): BlockMutation[] {
  const mutations: BlockMutation[] = [];
  const nextIds = new Set<string>();

  // 1. Upserts and moves (parent-first order because `nextList` is pre-order flattened)
  for (const next of nextList) {
    nextIds.add(next.id);
    const prev = prevMap.get(next.id);

    // A transport error may mean a lost acknowledgement. Even after an undo
    // returns the block to its original value we must verify the stored value.
    if (!prev || uncertain.has(next.id)) {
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

  // Include an undone insert whose acknowledgement may have been lost.
  for (const prevId of new Set([...prevMap.keys(), ...uncertain])) {
    if (!nextIds.has(prevId)) {
      mutations.push({
        kind: "delete_block",
        id: prevId,
      });
    }
  }

  return mutations;
}

export type EditorSaveState =
  | { status: "pending" | "saving" | "saved" }
  | { status: "retrying" | "error"; error: unknown; mutations: BlockMutation[] };

export interface MutationFlushQueueOptions {
  debounceMs?: number;
  onMutations: (mutations: BlockMutation[]) => Promise<void> | void;
  onSaveStateChange?: (state: EditorSaveState) => void;
  shouldRetry?: (error: unknown) => boolean;
}

interface PendingEdit {
  doc: JSONContent;
  submitted: boolean;
  failures: number;
}

/** Only a successful write advances the baseline. Each queued diff is computed
 * after the previous write settles, so it includes every unacknowledged edit. */
export class MutationFlushQueue {
  private baseline: { snapshots: Map<string, BlockSnapshot>; uncertain: ReadonlySet<string> };
  private pending: PendingEdit | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private inFlight: Promise<void> = Promise.resolve();
  private disposed = false;
  private onMutations: MutationFlushQueueOptions["onMutations"];

  constructor(initialBlocks: BlockRecord[], private readonly options: MutationFlushQueueOptions) {
    this.baseline = { snapshots: blockRecordsToSnapshotMap(initialBlocks), uncertain: new Set() };
    this.onMutations = options.onMutations;
  }

  public setCallback(onMutations: MutationFlushQueueOptions["onMutations"]): void {
    this.onMutations = onMutations;
  }

  public reset(blocks: BlockRecord[], syncedDoc?: JSONContent): void {
    this.discardPending();
    const records = blockRecordsToSnapshotMap(blocks);
    this.baseline = {
      uncertain: new Set(),
      snapshots: syncedDoc
        ? new Map(tiptapDocToSnapshots(syncedDoc, records).map((s) => [s.id, s]))
        : records,
    };
  }

  /** Used after an explicit conflict resolution has persisted the merged content. */
  public discardPending(): void {
    this.cancelTimer();
    this.pending = null;
    this.inFlight = Promise.resolve();
  }

  public schedule(doc: JSONContent): void {
    this.disposed = false;
    this.pending = { doc, submitted: false, failures: 0 };
    this.options.onSaveStateChange?.({ status: "pending" });
    this.scheduleFlush(this.options.debounceMs ?? 300);
  }

  public hasPending(): boolean {
    return this.pending !== null;
  }

  public acknowledgedBlocks(): ReadonlyMap<string, BlockSnapshot> {
    return this.baseline.snapshots;
  }

  public uncertainBlocks(): ReadonlySet<string> {
    return this.baseline.uncertain;
  }

  public flushNow(overrideDoc?: JSONContent): Promise<void> {
    this.cancelTimer();
    if (overrideDoc) this.pending = { doc: overrideDoc, submitted: false, failures: 0 };
    const edit = this.pending;
    if (!edit || edit.submitted) return this.inFlight;
    edit.submitted = true;

    // A tab switch can replace both the callback and the baseline before this
    // task runs. Keep both associated with the page that produced the edit.
    const save = this.onMutations;
    const baseline = this.baseline;
    const run = async () => {
      if (this.pending === edit) this.options.onSaveStateChange?.({ status: "saving" });
      let mutations: BlockMutation[] = [];
      try {
        const nextList = tiptapDocToSnapshots(edit.doc, baseline.snapshots);
        mutations = diffBlockSnapshots(baseline.snapshots, nextList, baseline.uncertain);
        if (mutations.length) {
          baseline.uncertain = new Set(mutations.map(m => m.id));
          await save(mutations);
          baseline.uncertain = new Set();
        }
        baseline.snapshots = new Map(nextList.map((s) => [s.id, s]));
      } catch (error) {
        // A newer edit already includes this one. Leave its own timer intact.
        if (this.pending === edit) {
          edit.submitted = false;
          const retry = !this.disposed && edit.failures < 3 && (this.options.shouldRetry?.(error) ?? true);
          if (retry) this.scheduleFlush(1000 * 2 ** edit.failures++);
          this.options.onSaveStateChange?.({ status: retry ? "retrying" : "error", error, mutations });
        }
        throw error;
      }
      if (this.pending === edit) {
        this.pending = null;
        this.options.onSaveStateChange?.({ status: "saved" });
      }
    };

    this.inFlight = this.inFlight.then(run, run);
    return this.inFlight;
  }

  public dispose(): void {
    this.disposed = true;
    this.cancelTimer();
    // Let a final submitted write finish and acknowledge its encrypted draft.
    if (!this.pending?.submitted) this.pending = null;
  }

  private scheduleFlush(delay: number): void {
    this.cancelTimer();
    this.timer = setTimeout(() => {
      this.timer = null;
      // Background errors are surfaced through onSaveStateChange. Imperative
      // callers still get the rejection and can stop an export or snapshot.
      void this.flushNow().catch(() => {});
    }, delay);
  }

  private cancelTimer(): void {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
  }
}
