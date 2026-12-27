import { afterEach, describe, expect, it } from "vitest";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { DatabaseRefresh } from "../refresh";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { resolve, promise };
}

function fixture() {
  const reads: Array<ReturnType<typeof deferred<string>>> = [];
  const applied: string[] = [];
  const refresh = new DatabaseRefresh(async (_, current) => {
    const read = deferred<string>();
    reads.push(read);
    const response = await read.promise;
    if (current()) applied.push(response);
  });
  refresh.open();
  return { refresh, reads, applied };
}

describe("多维表后台同步刷新", () => {
  afterEach(() => useWorkspaceStore.getState().clearAllDecryptedState());

  it("reacts to every active workspace pull independently of the timestamp/status read", () => {
    useWorkspaceStore.setState({ activeWorkspaceId: "workspace", syncStatus: null });
    const emit = (workspace_id: string, pulled_ops: number) =>
      useWorkspaceStore.getState().handleSyncProgressEvent({
        workspace_id, pulled_ops, state: "idle", pushed_ops: 0, uploaded_blobs: 0,
        conflicts_count: 0, message: "",
      });
    emit("other", 10);
    emit("workspace", 0);
    expect(useWorkspaceStore.getState().remoteRevision).toBe(0);
    emit("workspace", 1);
    emit("workspace", 1);
    expect(useWorkspaceStore.getState().remoteRevision).toBe(2);
    expect(useWorkspaceStore.getState().syncStatus).toBeNull();
  });

  it("ignores prior responses and reads after the table is closed", async () => {
    const { refresh, reads, applied } = fixture();
    refresh.refresh();
    reads[1].resolve("new");
    reads[0].resolve("old");
    await Promise.resolve();
    expect(applied).toEqual(["new"]);
    refresh.refresh();
    refresh.close();
    reads[2].resolve("other workspace");
    await Promise.resolve();
    expect(applied).toEqual(["new"]);
  });

  it("keeps active input and coalesces sync signals until its blur write completes", async () => {
    const { refresh, reads, applied } = fixture();
    reads[0].resolve("initial");
    await Promise.resolve();
    refresh.refresh();
    refresh.focus();
    reads[1].resolve("outdated");
    refresh.refresh();
    refresh.refresh();
    refresh.blur();
    const save = deferred<boolean>();
    const saved = refresh.write(save.promise);
    await Promise.resolve();
    expect(reads).toHaveLength(2);
    expect(applied).toEqual(["initial"]);
    save.resolve(true);
    await saved;
    expect(reads).toHaveLength(3);
    reads[2].resolve("after input");
    await Promise.resolve();
    expect(applied).toEqual(["initial", "after input"]);
  });
});
