import { beforeEach, describe, expect, it, vi } from "vitest";
import type { BlockMutation, BlockRecord, PageBlocksResponse } from "@cloudnotes/shared-types";
import { blocksToTiptapDoc, blockRecordsToSnapshotMap, tiptapDocToSnapshots } from "@cloudnotes/editor";
import { DocumentSession, readDraft } from "./documentSession";
import * as ipc from "@/lib/ipc";
import { openDraftCache } from "./offlineDraft";
import { setWebSession, type WebSessionUser } from "@/lib/web";

vi.mock("./offlineDraft", () => ({ openDraftCache: vi.fn() }));
vi.mock("@/lib/ipc", () => ({
  isTauriRuntime: () => true,
  applyCheckedBlockMutations: vi.fn(),
  getPageBlocks: vi.fn(),
  getPageDraft: vi.fn(),
  savePageDraft: vi.fn(),
  deletePageDraft: vi.fn(),
}));

const block: BlockRecord = {
  id: "a", page_id: "p", block_type: "paragraph", parent_id: null,
  order_key: "A", hlc: "a1", plain_text: "old", content_json: '[{"type":"text","text":"old"}]',
  props_json: "{}", created_at: 0, updated_at: 0, is_deleted: false,
};
const page = { page: { id: "p" }, blocks: [block], hlc: "a1" } as PageBlocksResponse;
const doc = blocksToTiptapDoc([block]);
const baseline = new Map(tiptapDocToSnapshots(doc, blockRecordsToSnapshotMap([block])).map(s => [s.id, s]));
const edited = structuredClone(doc);
edited.content![0].content![0].text = "new";
const mutation: BlockMutation = { kind: "delete_block", id: "a" };

describe("page sessions", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(openDraftCache).mockResolvedValue(null);
    vi.mocked(ipc.getPageBlocks).mockResolvedValue(page);
    vi.mocked(ipc.getPageDraft).mockResolvedValue(null);
    vi.mocked(ipc.savePageDraft).mockResolvedValue();
    vi.mocked(ipc.deletePageDraft).mockResolvedValue();
  });

  it("ignores responses superseded by another load or a local edit", async () => {
    const session = new DocumentSession("ws", "p", "left", vi.fn());
    let finish!: (value: PageBlocksResponse) => void;
    vi.mocked(ipc.getPageBlocks).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    const slow = session.load(true);
    await Promise.resolve();
    expect((await session.load(true))?.hlc).toBe("a1");
    finish({ ...page, hlc: "stale" });
    expect(await slow).toBeNull();
    expect(session.hlc).toBe("a1");
    const incoming = session.load(false);
    await Promise.resolve();
    session.edit(edited, baseline);
    expect(await incoming).toBeNull();
    await session.clearDraft();
  });

  it("carries confirmed per-block versions through delete, undo, and rejection", async () => {
    const session = new DocumentSession("ws", "p", "right", vi.fn());
    await session.load(true);
    expect(session.expected([mutation, { ...mutation, id: "b" }])).toEqual({ a: "a1", b: null });
    vi.mocked(ipc.applyCheckedBlockMutations).mockResolvedValueOnce({
      block_hlcs: { a: "a2" }, latest_hlc: "a2", page_id: "p", applied_count: 1, updated_block_ids: ["a"],
    }).mockRejectedValueOnce(new Error("offline"));
    await session.save([mutation]);
    await expect(session.save([{ kind: "upsert_block", ...baseline.get("a")! }])).rejects.toThrow("offline");
    expect(session.expected([mutation])).toEqual({ a: "a2" });
    expect(ipc.applyCheckedBlockMutations).toHaveBeenLastCalledWith(expect.objectContaining({ expected_hlcs: { a: "a2" } }));
  });

  it("retains encrypted drafts on failure, merges only local changes, and deletes by id after acknowledgement", async () => {
    const session = new DocumentSession("ws", "p", "right", vi.fn());
    await session.load(true);
    session.edit(edited, baseline);
    vi.mocked(ipc.applyCheckedBlockMutations).mockRejectedValueOnce(new Error("conflict"));
    await expect(session.save([mutation])).rejects.toThrow("conflict");
    expect(ipc.deletePageDraft).not.toHaveBeenCalled();
    const draft = vi.mocked(ipc.savePageDraft).mock.calls[0][2];
    expect(readDraft(draft, "a1", [block])).toEqual({ doc: edited, conflict: null, changed: false });
    expect(readDraft(draft, "other-device", [block]).conflict).toMatchObject({
      mutations: [{ id: "a", plain_text: "new" }],
      expectedHlcs: { a: "a1" },
    });
    await session.clearDraft();
    expect(ipc.deletePageDraft).toHaveBeenCalledWith("ws", "p", draft.id, "right");
  });

  it("serializes delayed draft writes before clearing and reopening the same pane", async () => {
    const session = new DocumentSession("ws", "p", "left", vi.fn());
    let finish!: () => void;
    vi.mocked(ipc.savePageDraft).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    session.edit(edited, baseline);
    const cleared = session.clearDraft();
    const next = new DocumentSession("ws", "p", "left", vi.fn()).load(true);
    await Promise.resolve();
    expect(ipc.deletePageDraft).not.toHaveBeenCalled();
    expect(ipc.getPageDraft).not.toHaveBeenCalled();
    finish();
    await Promise.all([cleared, next]);
    expect(ipc.deletePageDraft).toHaveBeenCalledBefore(vi.mocked(ipc.getPageDraft));
  });

  it("protects a remote paragraph even when another write has made the page HLC equal", async () => {
    const session = new DocumentSession("ws", "p", "left", vi.fn());
    const second = { ...block, id: "b", order_key: "B", hlc: "b1" };
    const blocks = [block, second];
    vi.mocked(ipc.getPageBlocks).mockResolvedValueOnce({ ...page, hlc: "latest", blocks });
    await session.load(true);
    const original = blocksToTiptapDoc(blocks);
    const base = new Map(tiptapDocToSnapshots(original, blockRecordsToSnapshotMap(blocks)).map(b => [b.id, b]));
    original.content![0].content![0].text = "new first paragraph";
    session.edit(original, base);
    await session.clearDraft();
    const draft = vi.mocked(ipc.savePageDraft).mock.calls[0][2];
    const remote = { ...second, plain_text: "other device", hlc: "b2" };
    const parsed = readDraft(draft, "latest", [block, remote]);
    expect(parsed.changed).toBe(true);
    expect(parsed.conflict?.mutations).toMatchObject([{ id: "a", plain_text: "new first paragraph" }]);
    expect(parsed.conflict?.expectedHlcs).toEqual({ a: "a1" });
  });

  it("keeps an undone unacknowledged edit visible for comparison after a crash", async () => {
    const session = new DocumentSession("ws", "p", "left", vi.fn());
    await session.load(true);
    session.edit(doc, baseline, new Set(["a"]));
    await session.clearDraft();
    const draft = vi.mocked(ipc.savePageDraft).mock.calls[0][2];
    const restored = readDraft(draft, "a2", [{ ...block, hlc: "a2", plain_text: "unacknowledged write" }]);
    expect(restored.conflict?.mutations).toMatchObject([{ id: "a", plain_text: "old" }]);
  });

  it("does not advance the version map after a partial server acknowledgement", async () => {
    const session = new DocumentSession("ws", "p", "left", vi.fn());
    await session.load(true);
    vi.mocked(ipc.applyCheckedBlockMutations).mockResolvedValueOnce({
      page_id: "p", latest_hlc: "a2", applied_count: 1, updated_block_ids: ["a"], block_hlcs: {},
    });
    await expect(session.save([{ kind: "upsert_block", ...baseline.get("a")! }])).rejects.toThrow("升级");
    expect(session.expected([mutation])).toEqual({ a: "a1" });
  });

  it("checks deleted and unexpected versions but accepts a missing cancelled insertion", async () => {
    const session = new DocumentSession("ws", "p", "left", vi.fn());
    await session.load(true);
    const ack = { page_id: "p", latest_hlc: "a2", applied_count: 0, updated_block_ids: [], block_hlcs: {} };
    vi.mocked(ipc.applyCheckedBlockMutations).mockResolvedValueOnce(ack)
      .mockResolvedValueOnce({ ...ack, block_hlcs: { a: "a2", b: "b2" } })
      .mockResolvedValueOnce(ack);
    await expect(session.save([mutation])).rejects.toThrow("升级");
    await expect(session.save([mutation])).rejects.toThrow("升级");
    await session.save([{ ...mutation, id: "b" }]);
    expect(session.expected([mutation, { ...mutation, id: "b" }])).toEqual({ a: "a1", b: null });
  });

  it("retains server drafts if local database access is denied without overwriting the cache", async () => {
    const error = new Error("denied");
    const warn = vi.fn();
    const write = vi.fn();
    vi.mocked(openDraftCache).mockResolvedValueOnce({
      read: vi.fn().mockRejectedValue(error), write, clear: vi.fn(),
    });
    const session = new DocumentSession("ws", "p", "left", vi.fn(), warn);
    expect((await session.load(true))?.hlc).toEqual("a1");
    session.edit(edited, baseline);
    await session.clearDraft();
    expect(warn).toHaveBeenCalledWith(error);
    expect(ipc.savePageDraft).toHaveBeenCalledOnce();
    expect(write).not.toHaveBeenCalled();
  });

  it("never forwards queued draft or body writes across a logout and re-login", async () => {
    const session = new DocumentSession("ws", "p", "left", vi.fn());
    await session.load(true);
    session.edit(edited, baseline);
    setWebSession({ session_id: "other" } as WebSessionUser);
    setWebSession(null);
    await expect(session.save([mutation])).rejects.toThrow("会话");
    await expect(session.clearDraft()).rejects.toThrow("会话");
    expect(ipc.savePageDraft).not.toHaveBeenCalled();
    expect(ipc.deletePageDraft).not.toHaveBeenCalled();
    expect(ipc.applyCheckedBlockMutations).not.toHaveBeenCalled();
  });
});
