import type { BlockMutation } from "@cloudnotes/shared-types";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MutationFlushQueue } from "../codec/mutationTracker";

function doc(first: string, second = "original") {
  return {
    type: "doc",
    content: [first, second].map((text, i) => ({
      type: "paragraph",
      attrs: { blockId: i ? "b" : "a" },
      content: [{ type: "text", text }],
    })),
  };
}

function deferred() {
  let resolve!: () => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<void>((res, rej) => { resolve = res; reject = rej; });
  return { resolve, reject, promise };
}

describe("acknowledged block saves", () => {
  afterEach(() => vi.useRealTimers());

  it("includes the failed paragraph when another paragraph is edited", async () => {
    const save = vi.fn<(mutations: BlockMutation[]) => Promise<void>>()
      .mockRejectedValueOnce(new Error("offline")).mockResolvedValue(undefined);
    const queue = new MutationFlushQueue([], { onMutations: save });
    queue.reset([], doc("original"));
    queue.schedule(doc("first edit"));
    await expect(queue.flushNow()).rejects.toThrow("offline");
    expect(queue.hasPending()).toBe(true);
    queue.schedule(doc("first edit", "second edit"));
    await queue.flushNow();
    expect(save.mock.calls[1][0]).toMatchObject([
      { id: "a", plain_text: "first edit" },
      { id: "b", plain_text: "second edit" },
    ]);
    expect(queue.hasPending()).toBe(false);
  });

  it.each([true, false])("diffs queued edits only after the preceding write settles (failed=%s)", async (failed) => {
    const slow = deferred();
    const save = vi.fn<(mutations: BlockMutation[]) => Promise<void>>()
      .mockReturnValueOnce(slow.promise).mockResolvedValue(undefined);
    const queue = new MutationFlushQueue([], { onMutations: save });
    queue.reset([], doc("original"));
    const first = queue.flushNow(doc("one"));
    const second = queue.flushNow(doc("one", "two"));
    await Promise.resolve();
    expect(save).toHaveBeenCalledTimes(1);
    expect(queue.hasPending()).toBe(true);
    if (failed) {
      slow.reject(new Error("unreachable"));
      await expect(first).rejects.toThrow("unreachable");
    } else {
      slow.resolve();
      await first;
    }
    await second;
    expect(save.mock.calls[1][0].map(m => m.id)).toEqual(failed ? ["a", "b"] : ["b"]);
    expect(queue.hasPending()).toBe(false);
  });

  it("bounds retries, surfaces failures, and supports manual retry after exhaustion", async () => {
    vi.useFakeTimers();
    const save = vi.fn<() => Promise<void>>().mockRejectedValue(new Error("offline"));
    const states: string[] = [];
    const queue = new MutationFlushQueue([], {
      onMutations: save,
      onSaveStateChange: state => states.push(state.status),
    });
    queue.schedule(doc("unsaved"));
    await vi.runAllTimersAsync();
    expect(save).toHaveBeenCalledTimes(4);
    expect(states).toContain("retrying");
    expect(states.at(-1)).toBe("error");
    expect(queue.hasPending()).toBe(true);
    save.mockResolvedValue(undefined);
    await queue.flushNow();
    expect(states.at(-1)).toBe("saved");
    expect(queue.hasPending()).toBe(false);
  });

  it("verifies the original text after undoing a write with a lost acknowledgement", async () => {
    const save = vi.fn<(mutations: BlockMutation[]) => Promise<void>>()
      .mockRejectedValueOnce(new Error("lost reply"))
      .mockRejectedValueOnce(new Error("conflict"));
    const queue = new MutationFlushQueue([], { onMutations: save, shouldRetry: () => false });
    queue.reset([], doc("original"));
    await expect(queue.flushNow(doc("changed"))).rejects.toThrow("lost reply");
    expect([...queue.uncertainBlocks()]).toEqual(["a"]);
    await expect(queue.flushNow(doc("original"))).rejects.toThrow("conflict");
    expect(save.mock.calls[1][0]).toMatchObject([{ kind: "upsert_block", id: "a", plain_text: "original" }]);
    expect(queue.hasPending()).toBe(true);
  });

  it("verifies the deletion after undoing an insert whose reply was lost", async () => {
    const save = vi.fn<(mutations: BlockMutation[]) => Promise<void>>()
      .mockRejectedValueOnce(new Error("lost reply")).mockResolvedValue(undefined);
    const queue = new MutationFlushQueue([], { onMutations: save });
    const initial = doc("initial");
    initial.content.pop();
    queue.reset([], initial);
    await expect(queue.flushNow(doc("initial", "possibly inserted"))).rejects.toThrow("lost reply");
    await queue.flushNow(initial);
    expect(save.mock.calls[1][0]).toEqual([{ kind: "delete_block", id: "b" }]);
    expect(queue.hasPending()).toBe(false);
  });

  it("never retries version conflicts automatically, and can discard after a merge", async () => {
    vi.useFakeTimers();
    const save = vi.fn().mockRejectedValue(new Error("conflict"));
    const changes = vi.fn();
    const queue = new MutationFlushQueue([], {
      onMutations: save, shouldRetry: () => false, onSaveStateChange: changes,
    });
    queue.reset([], doc("original"));
    queue.schedule(doc("local"));
    await vi.runAllTimersAsync();
    expect(changes).toHaveBeenLastCalledWith(expect.objectContaining({
      status: "error", mutations: [expect.objectContaining({ id: "a", plain_text: "local" })],
    }));
    queue.discardPending();
    await queue.flushNow();
    expect(save).toHaveBeenCalledTimes(1);
    expect(queue.hasPending()).toBe(false);
  });

  it("does not route an old queued write to another page or change its baseline", async () => {
    const before = vi.fn();
    const after = vi.fn();
    const queue = new MutationFlushQueue([], { onMutations: before });
    const oldWrite = queue.flushNow(doc("old"));
    queue.setCallback(after);
    queue.reset([], doc("other"));
    await oldWrite;
    await queue.flushNow(doc("other"));
    expect(before).toHaveBeenCalledOnce();
    expect(after).not.toHaveBeenCalled();
  });
});
