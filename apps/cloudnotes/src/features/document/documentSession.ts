import {
  diffBlockSnapshots,
  tiptapDocToSnapshots,
  type BlockSnapshot,
  type EditorDocument,
} from "@cloudnotes/editor";
import type { BlockMutation, BlockRecord } from "@cloudnotes/shared-types";
import {
  applyCheckedBlockMutations,
  deletePageDraft,
  getPageBlocks,
  getPageDraft,
  savePageDraft,
} from "@/lib/ipc";
import { openDraftCache, type DraftCache } from "./offlineDraft";
import { remoteAddress } from "@/lib/connection";
import { webSessionGeneration } from "@/lib/web";

export type SavedDraft = NonNullable<Awaited<ReturnType<typeof getPageDraft>>>;
export interface Conflict {
  mutations: BlockMutation[];
  expectedHlcs: Record<string, string | null>;
}

type Versions = ReadonlyMap<string, string>;
function expectedVersions(mutations: BlockMutation[], versions: Versions) {
  return Object.fromEntries(mutations.map(({ id }) => [id, versions.get(id) ?? null]));
}

// Keep the original baseline inside the encrypted draft. Diffs against the
// *current* page would turn another device's insertions into local deletions.
export function readDraft(draft: SavedDraft, currentHlc: string, currentBlocks: BlockRecord[]) {
  const { cloudNotesBase, cloudNotesVersion, cloudNotesUncertain, ...doc } = JSON.parse(draft.doc_json);
  if (doc.type !== "doc" || !Array.isArray(doc.content)) throw new Error("草稿格式不正确");
  if (!Array.isArray(cloudNotesBase)) throw new Error("草稿缺少原始版本，无法安全合并。");
  const original = cloudNotesBase as (BlockSnapshot & { hlc?: string })[];
  const base = new Map(original.map(b => [b.id, b]));
  // The maximum HLC can match after a successful write even when this device
  // never received a concurrent change to a different paragraph.
  const changed = currentHlc !== draft.base_hlc || currentBlocks.length !== base.size ||
    currentBlocks.some(b => base.get(b.id)?.hlc !== b.hlc);
  let conflict: Conflict | null = null;
  if (changed) {
    const uncertain = new Set<string>(cloudNotesUncertain ?? []);
    const mutations = diffBlockSnapshots(base, tiptapDocToSnapshots(doc, base), uncertain);
    if (mutations.length) {
      const known = new Map<string, string>();
      for (const b of original) if (b.hlc) known.set(b.id, b.hlc);
      conflict = { mutations, expectedHlcs: expectedVersions(mutations, known) };
    }
  }
  return { doc: doc as EditorDocument, conflict, changed };
}

// When a tab is closed then immediately reopened, its final write may still
// be running. Only readers of that page/pane need to wait for it.
const writing = new Map<string, Set<Promise<unknown>>>();

export class DocumentSession {
  private revision = 0;
  private versions: Versions = new Map();
  private draftId: string | null = null;
  private draftTimer: ReturnType<typeof setTimeout> | null = null;
  private nextDraft: (() => SavedDraft) | null = null;
  private draftWrites = Promise.resolve();
  private localWrites = Promise.resolve();
  private cache: DraftCache = null;
  private draftVersion = 0;
  private readonly endpoint = remoteAddress();
  private readonly generation = webSessionGeneration();
  private readonly key: string;
  hlc = "";

  constructor(
    readonly workspaceId: string,
    readonly pageId: string,
    readonly pane: "left" | "right",
    private readonly onDraftError: (error: unknown | null) => void,
    private readonly cacheError: (error: unknown | null) => void = () => {},
  ) {
    this.key = JSON.stringify([this.endpoint, this.generation, workspaceId, pageId, pane]);
  }

  private assertSession() {
    if (this.endpoint !== remoteAddress() || this.generation !== webSessionGeneration()) {
      throw new Error("登录会话已切换，无法写入原工作区。");
    }
  }

  private track<T>(task: Promise<T>) {
    const tasks = writing.get(this.key) ?? new Set<Promise<unknown>>();
    writing.set(this.key, tasks);
    tasks.add(task);
    const done = () => {
      tasks.delete(task);
      if (!tasks.size) writing.delete(this.key);
    };
    void task.then(done, done);
    return task;
  }

  invalidate() { this.revision++; }

  async load(includeDraft: boolean) {
    const revision = ++this.revision;
    const { workspaceId, pageId, pane } = this;
    // Allow the previous editor's unmount flush to enter its promise chain.
    await Promise.resolve();
    while (revision === this.revision && writing.has(this.key)) {
      await Promise.allSettled(writing.get(this.key)!);
    }
    if (revision !== this.revision) return null;
    try {
      this.assertSession();
      const [response, serverDraft, local] = await Promise.all([
        getPageBlocks(workspaceId, pageId),
        includeDraft ? getPageDraft(workspaceId, pageId, pane) : null,
        includeDraft ? openDraftCache(workspaceId, pageId, pane)
          .then(async cache => ({ cache, draft: await cache?.read() }))
          .catch(err => {
            // Private browsing or a denied IndexedDB transaction should not
            // hide server notes, nor replace an unreadable local recovery copy.
            if (revision === this.revision) this.cacheError(err);
            return null;
          }) : null,
      ]);
      const localDraft = local?.draft;
      if (revision !== this.revision) return null;
      this.assertSession();
      const version = (value?: SavedDraft | null) =>
        Number(value && JSON.parse(value.doc_json).cloudNotesVersion) || 0;
      const draft = localDraft && version(localDraft) >= version(serverDraft) ? localDraft : serverDraft;
      this.hlc = response.hlc;
      this.versions = new Map(response.blocks.map(b => [b.id, b.hlc]));
      if (includeDraft) {
        this.cache = local?.cache ?? null;
        if (local) this.cacheError(null);
        this.draftId = draft?.id ?? null;
        this.draftVersion = version(draft);
      }
      return { ...response, draft };
    } catch (err) {
      if (revision !== this.revision) return null;
      throw err;
    }
  }

  expected(mutations: BlockMutation[]) {
    return expectedVersions(mutations, this.versions);
  }

  async save(mutations: BlockMutation[]) {
    const draft = this.flushDraft();
    this.assertSession();
    const expected = this.expected(mutations);
    const write = applyCheckedBlockMutations({
      workspace_id: this.workspaceId,
      page_id: this.pageId,
      mutations,
      expected_hlcs: expected,
    }).then(res => {
      // A cancelled new insertion may never have existed on the server.
      // Every other mutation (including a tombstone) needs its own version.
      const hlcs = res.block_hlcs;
      if (res.page_id !== this.pageId || !res.latest_hlc || !hlcs ||
          Object.keys(hlcs).some(id => !Object.hasOwn(expected, id)) ||
          mutations.some(({ kind, id }) => {
            if (kind === "delete_block" && expected[id] === null && !Object.hasOwn(hlcs, id)) return false;
            return typeof hlcs[id] !== "string" || !hlcs[id];
          })) {
        throw new Error("服务器没有返回完整的块版本，请升级 CloudNotes 服务器后重试。");
      }
      this.hlc = res.latest_hlc;
      this.versions = new Map([...this.versions, ...Object.entries(hlcs)]);
      return res;
    }, async error => {
      // A lock or window switch may follow immediately after a failed save.
      await draft;
      throw error;
    });
    return this.track(write);
  }

  edit(doc: EditorDocument, base: ReadonlyMap<string, BlockSnapshot>, uncertain: ReadonlySet<string> = new Set()) {
    this.invalidate();
    const { versions, hlc } = this;
    const first = !this.draftId;
    const id = this.draftId ??= Array.from(crypto.getRandomValues(new Uint32Array(4))).join("-");
    const version = this.draftVersion = Math.max(Date.now(), this.draftVersion + 1);
    this.nextDraft = () => ({
      id,
      base_hlc: hlc,
      doc_json: JSON.stringify({
        ...doc,
        cloudNotesVersion: version,
        cloudNotesUncertain: [...uncertain],
        cloudNotesBase: Array.from(base.values(), b => ({ ...b, hlc: versions.get(b.id) })),
      }),
    });
    // Save the first keystroke immediately, then coalesce bursts of typing.
    if (first) void this.flushDraft();
    else this.draftTimer ??= setTimeout(() => void this.flushDraft(), 200);
  }

  private flushDraft() {
    if (this.draftTimer !== null) clearTimeout(this.draftTimer);
    this.draftTimer = null;
    const next = this.nextDraft;
    if (next) {
      this.nextDraft = null;
      const draft = next();
      const cache = this.cache;
      // Keep local encryption independent of a stalled server request. A
      // draft is recoverable if at least one store acknowledged this version.
      const local = cache ? this.localWrites.then(() => cache.write(draft)).then(
        () => { this.cacheError(null); return true; },
        err => { this.cacheError(err); return false; },
      ) : Promise.resolve(false);
      this.localWrites = this.track(local.then(() => {}));
      this.draftWrites = this.track(this.draftWrites.then(async () => {
        try {
          this.assertSession();
          await savePageDraft(this.workspaceId, this.pageId, draft, this.pane);
          this.onDraftError(null);
        } catch (err) {
          this.onDraftError(await local ? null : err);
        }
      }));
    }
    return Promise.all([this.localWrites, this.draftWrites]);
  }

  clearDraft() {
    const id = this.draftId;
    this.draftId = null;
    this.nextDraft = null;
    if (!id) return Promise.resolve();
    this.flushDraft();
    const cache = this.cache;
    const local = this.localWrites.then(() => cache?.clear(id));
    const server = this.draftWrites.then(() => {
      this.assertSession();
      return deletePageDraft(this.workspaceId, this.pageId, id, this.pane);
    });
    return this.track(Promise.all([local, server]).then(() => {}, err => {
      this.draftId ??= id;
      throw err;
    }));
  }
}
