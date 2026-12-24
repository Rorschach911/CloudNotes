import { describe, expect, it, vi } from "vitest";
import type { BlockMutation, BlockRecord, EnhancedTableData } from "@cloudnotes/shared-types";
import {
  blockRecordsToSnapshotMap,
  blocksToTiptapDoc,
  extractPlainText,
  extractTocHeadings,
  tiptapDocToSnapshots,
} from "../codec/blockCodec";
import { diffBlockSnapshots, MutationFlushQueue } from "../codec/mutationTracker";
import { compareOrderKeys, generateOrderKeyBetween } from "../utils/fractionalIndex";

function makeRecord(partial: Partial<BlockRecord> & Pick<BlockRecord, "id" | "order_key" | "block_type">): BlockRecord {
  return {
    page_id: "page-1",
    parent_id: null,
    props_json: "{}",
    content_json: "[]",
    plain_text: "",
    is_deleted: false,
    created_at: 1700000000,
    updated_at: 1700000000,
    hlc: "hlc-1",
    ...partial,
  };
}

describe("Base62 fractional index", () => {
  it("generates strictly ordered keys between arbitrary neighbors", () => {
    const a = generateOrderKeyBetween(null, null);
    const before = generateOrderKeyBetween(null, a);
    const after = generateOrderKeyBetween(a, null);
    const mid = generateOrderKeyBetween(a, after);

    expect(compareOrderKeys(before, a)).toBe(-1);
    expect(compareOrderKeys(a, mid)).toBe(-1);
    expect(compareOrderKeys(mid, after)).toBe(-1);

    // Adjacent characters 'A' and 'B' still bisect cleanly
    const betweenAB = generateOrderKeyBetween("A", "B");
    expect(compareOrderKeys("A", betweenAB)).toBe(-1);
    expect(compareOrderKeys(betweenAB, "B")).toBe(-1);
  });
});

describe("BlockRecord <-> TipTap ProseMirror roundtrip & incremental diff", () => {
  const tableData: EnhancedTableData = {
    hasHeaderRow: true,
    hasHeaderCol: true,
    colWidths: [180, 220],
    rows: [
      [
        { align: "left", bgColor: "blue", content: [{ type: "paragraph", content: [{ type: "text", text: "指标" }] }] },
        { align: "right", bgColor: null, content: [{ type: "paragraph", content: [{ type: "text", text: "数值" }] }] },
      ],
      [
        {
          align: "left",
          bgColor: null,
          content: [
            {
              type: "paragraph",
              content: [
                { type: "pageLink", attrs: { targetPageId: "page-2", label: "加密方案" } },
                { type: "text", text: " " },
                { type: "inlineMath", attrs: { latex: "O(1)" } },
              ],
            },
          ],
        },
        { align: "center", bgColor: "yellow", content: [{ type: "paragraph", content: [{ type: "text", text: "99.9%" }] }] },
      ],
    ],
  };

  const sampleBlocks: BlockRecord[] = [
    makeRecord({
      id: "01HAAA00000000000000000001",
      order_key: "B",
      block_type: "heading",
      props_json: JSON.stringify({ level: 1, isToggleable: true, collapsed: false }),
      content_json: JSON.stringify([{ type: "text", text: "CloudNotes 架构总览" }]),
      plain_text: "CloudNotes 架构总览",
    }),
    makeRecord({
      id: "01HAAA00000000000000000002",
      order_key: "D",
      block_type: "paragraph",
      content_json: JSON.stringify([
        { type: "text", text: "参见 " },
        { type: "pageLink", attrs: { targetPageId: "page-2", label: "加密设计" } },
        { type: "text", text: " 与 " },
        { type: "blockRef", attrs: { targetPageId: "page-2", targetBlockId: "blk-99", label: "核心密钥" } },
      ]),
      plain_text: "参见 加密设计 与 核心密钥",
    }),
    makeRecord({
      id: "01HAAA00000000000000000003",
      order_key: "F",
      block_type: "table",
      props_json: JSON.stringify({
        hasHeaderRow: true,
        hasHeaderCol: true,
        colWidths: [180, 220],
      }),
      content_json: JSON.stringify(tableData),
      plain_text: "指标\t数值\n加密方案 O(1)\t99.9%",
    }),
    makeRecord({
      id: "01HAAA00000000000000000004",
      order_key: "H",
      block_type: "column_list",
      props_json: "{}",
      content_json: "[]",
    }),
    makeRecord({
      id: "01HAAA00000000000000000005",
      parent_id: "01HAAA00000000000000000004",
      order_key: "B",
      block_type: "column",
      props_json: JSON.stringify({ widthRatio: 0.4 }),
    }),
    makeRecord({
      id: "01HAAA00000000000000000006",
      parent_id: "01HAAA00000000000000000005",
      order_key: "B",
      block_type: "callout",
      props_json: JSON.stringify({ icon: "🔒", bgColor: "green" }),
      plain_text: "全库默认加密",
    }),
    makeRecord({
      id: "01HAAA00000000000000000007",
      parent_id: "01HAAA00000000000000000006",
      order_key: "B",
      block_type: "paragraph",
      content_json: JSON.stringify([{ type: "text", text: "全库默认加密" }]),
      plain_text: "全库默认加密",
    }),
    makeRecord({
      id: "01HAAA00000000000000000008",
      parent_id: "01HAAA00000000000000000004",
      order_key: "D",
      block_type: "column",
      props_json: JSON.stringify({ widthRatio: 0.6 }),
    }),
    makeRecord({
      id: "01HAAA00000000000000000009",
      parent_id: "01HAAA00000000000000000008",
      order_key: "B",
      block_type: "heading",
      props_json: JSON.stringify({ level: 2, isToggleable: false, collapsed: false }),
      content_json: JSON.stringify([{ type: "text", text: "右栏小节" }]),
      plain_text: "右栏小节",
    }),
    makeRecord({
      id: "01HAAA00000000000000000010",
      order_key: "J",
      block_type: "code_block",
      props_json: JSON.stringify({ language: "rust", wrapLines: true, caption: "加密入口" }),
      content_json: JSON.stringify([{ type: "text", text: "fn encrypt() {}" }]),
      plain_text: "fn encrypt() {}\n加密入口",
    }),
    makeRecord({
      id: "01HAAA00000000000000000011",
      order_key: "L",
      block_type: "math_block",
      props_json: JSON.stringify({ latex: "E = mc^2" }),
      plain_text: "E = mc^2",
    }),
    makeRecord({
      id: "01HAAA00000000000000000012",
      order_key: "N",
      block_type: "mermaid_block",
      props_json: JSON.stringify({ code: "graph LR\n  A-->B", viewMode: "split" }),
      plain_text: "graph LR\n  A-->B",
    }),
    makeRecord({
      id: "01HAAA00000000000000000013",
      order_key: "P",
      block_type: "database_ref",
      props_json: JSON.stringify({ databaseId: "db-reserved-1", viewId: "v1", title: "预留占位" }),
      plain_text: "预留占位",
    }),
  ];

  it("roundtrips complex blocks including tables, columns, pageLink, blockRef, and reserved database_ref with zero spurious mutations", () => {
    const doc = blocksToTiptapDoc(sampleBlocks);

    // Verify TOC extraction traverses nested columns too
    const headings = extractTocHeadings(doc);
    expect(headings).toEqual([
      { blockId: "01HAAA00000000000000000001", level: 1, text: "CloudNotes 架构总览" },
      { blockId: "01HAAA00000000000000000009", level: 2, text: "右栏小节" },
    ]);

    // Convert back to snapshots anchored to initial records
    const prevMap = blockRecordsToSnapshotMap(sampleBlocks);
    const roundtripped = tiptapDocToSnapshots(doc, prevMap);
    const byId = new Map(roundtripped.map((s) => [s.id, s]));

    // Verify table preserved hasHeaderRow, hasHeaderCol, colWidths, cell align/bgColor, and plain_text
    const tableSnap = byId.get("01HAAA00000000000000000003")!;
    expect(tableSnap.block_type).toBe("table");
    expect(tableSnap.plain_text).toContain("指标\t数值");
    expect(tableSnap.plain_text).toContain("加密方案");
    expect(tableSnap.plain_text).toContain("O(1)");
    const parsedTable = JSON.parse(tableSnap.content_json) as EnhancedTableData;
    expect(parsedTable.hasHeaderRow).toBe(true);
    expect(parsedTable.hasHeaderCol).toBe(true);
    expect(parsedTable.colWidths).toEqual([180, 220]);
    expect(parsedTable.rows[0][0].bgColor).toBe("blue");
    expect(parsedTable.rows[1][1].align).toBe("center");
    expect(parsedTable.rows[1][1].bgColor).toBe("yellow");

    // Verify columns preserved ratios & parent_id hierarchy
    const leftCol = byId.get("01HAAA00000000000000000005")!;
    const rightCol = byId.get("01HAAA00000000000000000008")!;
    expect(leftCol.parent_id).toBe("01HAAA00000000000000000004");
    expect(JSON.parse(leftCol.props_json).widthRatio).toBe(0.4);
    expect(JSON.parse(rightCol.props_json).widthRatio).toBe(0.6);

    // Verify callout plain_text & code/math/mermaid plain_text
    expect(byId.get("01HAAA00000000000000000006")!.plain_text).toBe("全库默认加密");
    expect(byId.get("01HAAA00000000000000000010")!.plain_text).toBe("fn encrypt() {}\n加密入口");
    expect(byId.get("01HAAA00000000000000000011")!.plain_text).toBe("E = mc^2");
    expect(byId.get("01HAAA00000000000000000012")!.plain_text).toBe("graph LR\n  A-->B");

    // Verify reserved database_ref roundtrips intact
    const dbRef = byId.get("01HAAA00000000000000000013")!;
    expect(dbRef.block_type).toBe("database_ref");
    expect(JSON.parse(dbRef.props_json).databaseId).toBe("db-reserved-1");

    // Verify second roundtrip against normalized baseline emits ZERO mutations
    const baseline = new Map(roundtripped.map((s) => [s.id, s]));
    const secondPass = tiptapDocToSnapshots(doc, baseline);
    expect(diffBlockSnapshots(baseline, secondPass)).toEqual([]);
  });

  it("produces minimal upsert_block, move_block, and delete_block mutations", () => {
    const doc = blocksToTiptapDoc(sampleBlocks);
    const initialSnaps = tiptapDocToSnapshots(doc, blockRecordsToSnapshotMap(sampleBlocks));
    const baseline = new Map(initialSnaps.map((s) => [s.id, s]));

    // Mutate doc:
    // 1. Edit heading text
    // 2. Move mermaid_block right after heading
    // 3. Delete math_block
    const cloned = structuredClone(doc);
    cloned.content![0].content = [{ type: "text", text: "CloudNotes 架构总览 v2" }];
    const mathIdx = cloned.content!.findIndex((n) => n.attrs?.blockId === "01HAAA00000000000000000011");
    cloned.content!.splice(mathIdx, 1);
    const mmdIdx = cloned.content!.findIndex((n) => n.attrs?.blockId === "01HAAA00000000000000000012");
    const [mmdNode] = cloned.content!.splice(mmdIdx, 1);
    cloned.content!.splice(1, 0, mmdNode);

    const nextSnaps = tiptapDocToSnapshots(cloned, baseline);
    const mutations = diffBlockSnapshots(baseline, nextSnaps);

    const upserts = mutations.filter((m) => m.kind === "upsert_block");
    const moves = mutations.filter((m) => m.kind === "move_block");
    const deletes = mutations.filter((m) => m.kind === "delete_block");

    expect(upserts).toHaveLength(1);
    expect(upserts[0].id).toBe("01HAAA00000000000000000001");
    expect(upserts[0].kind === "upsert_block" && upserts[0].plain_text).toBe("CloudNotes 架构总览 v2");

    expect(moves).toHaveLength(1);
    expect(moves[0].id).toBe("01HAAA00000000000000000012");
    if (moves[0].kind === "move_block") {
      // Strictly between heading ('B') and paragraph ('D')
      expect(compareOrderKeys("B", moves[0].new_order_key)).toBe(-1);
      expect(compareOrderKeys(moves[0].new_order_key, "D")).toBe(-1);
    }

    expect(deletes).toHaveLength(1);
    expect(deletes[0].id).toBe("01HAAA00000000000000000011");
  });

  it("flushes debounced mutations after 300ms and supports synchronous imperative flushNow()", async () => {
    vi.useFakeTimers();
    const received: BlockMutation[][] = [];
    const initialDoc = blocksToTiptapDoc(sampleBlocks.slice(0, 2));
    const queue = new MutationFlushQueue(sampleBlocks.slice(0, 2), {
      debounceMs: 300,
      onMutations: (m) => {
        received.push(m);
      },
    });
    queue.reset(sampleBlocks.slice(0, 2), initialDoc);

    // Schedule edit -> not flushed immediately
    const edited1 = structuredClone(initialDoc);
    edited1.content![0].content = [{ type: "text", text: "标题更新 1" }];
    queue.schedule(edited1);
    expect(received).toHaveLength(0);

    // Imperative flushNow() (e.g. before PIN lock or tab switch) flushes immediately!
    await queue.flushNow();
    expect(received).toHaveLength(1);
    expect(received[0][0].kind).toBe("upsert_block");

    // Second edit waits for 300ms debounce
    const edited2 = structuredClone(edited1);
    edited2.content![0].content = [{ type: "text", text: "标题更新 2" }];
    queue.schedule(edited2);
    vi.advanceTimersByTime(250);
    expect(received).toHaveLength(1);

    vi.advanceTimersByTime(60);
    await Promise.resolve();
    expect(received).toHaveLength(2);

    queue.dispose();
    vi.useRealTimers();
  });

  it("extracts plain_text accurately from inline pageLink, blockRef, and inlineMath", () => {
    const text = extractPlainText({
      type: "paragraph",
      content: [
        { type: "text", text: "公式 " },
        { type: "inlineMath", attrs: { latex: "a^2+b^2=c^2" } },
        { type: "text", text: " 引用 " },
        { type: "pageLink", attrs: { targetPageId: "p1", label: "几何笔记" } },
      ],
    });
    expect(text).toBe("公式 a^2+b^2=c^2 引用 几何笔记");
  });

  it("roundtrips nested lists, todos, toggles, synced blocks, and media blocks cleanly", () => {
    const nestedBlocks: BlockRecord[] = [
      makeRecord({
        id: "01HBBB00000000000000000001",
        order_key: "B",
        block_type: "bullet_list_item",
        content_json: JSON.stringify([{ type: "text", text: "父列表项" }]),
        plain_text: "父列表项",
      }),
      makeRecord({
        id: "01HBBB00000000000000000002",
        parent_id: "01HBBB00000000000000000001",
        order_key: "B",
        block_type: "todo_item",
        props_json: JSON.stringify({ checked: true }),
        content_json: JSON.stringify([{ type: "text", text: "嵌套已完成待办" }]),
        plain_text: "嵌套已完成待办",
      }),
      makeRecord({
        id: "01HBBB00000000000000000003",
        order_key: "D",
        block_type: "toggle",
        props_json: JSON.stringify({ summary: "展开详情", collapsed: true }),
      }),
      makeRecord({
        id: "01HBBB00000000000000000004",
        parent_id: "01HBBB00000000000000000003",
        order_key: "B",
        block_type: "paragraph",
        content_json: JSON.stringify([{ type: "text", text: "折叠内部正文" }]),
        plain_text: "折叠内部正文",
      }),
      makeRecord({
        id: "01HBBB00000000000000000005",
        order_key: "F",
        block_type: "synced_block",
        props_json: JSON.stringify({ sourceBlockId: "01HSRC00000000000000000001" }),
      }),
      makeRecord({
        id: "01HBBB00000000000000000006",
        parent_id: "01HBBB00000000000000000005",
        order_key: "B",
        block_type: "paragraph",
        content_json: JSON.stringify([{ type: "text", text: "同步内容" }]),
        plain_text: "同步内容",
      }),
      makeRecord({
        id: "01HBBB00000000000000000007",
        order_key: "H",
        block_type: "image",
        props_json: JSON.stringify({
          attachmentId: "att-1",
          src: "cn-blob://localhost/ws-1/att-1",
          width: 420,
          align: "center",
          caption: "加密架构图",
        }),
        plain_text: "加密架构图",
      }),
      makeRecord({
        id: "01HBBB00000000000000000008",
        order_key: "J",
        block_type: "bookmark",
        props_json: JSON.stringify({
          url: "https://example.com",
          title: "示例网站",
          description: "书签描述",
        }),
        plain_text: "示例网站 书签描述 https://example.com",
      }),
    ];

    const doc = blocksToTiptapDoc(nestedBlocks);
    const snaps = tiptapDocToSnapshots(doc, blockRecordsToSnapshotMap(nestedBlocks));
    const byId = new Map(snaps.map((s) => [s.id, s]));

    expect(byId.get("01HBBB00000000000000000001")?.block_type).toBe("bullet_list_item");
    expect(byId.get("01HBBB00000000000000000002")?.parent_id).toBe("01HBBB00000000000000000001");
    expect(JSON.parse(byId.get("01HBBB00000000000000000002")!.props_json).checked).toBe(true);
    expect(JSON.parse(byId.get("01HBBB00000000000000000003")!.props_json).collapsed).toBe(true);
    expect(byId.get("01HBBB00000000000000000003")?.plain_text).toBe("展开详情\n折叠内部正文");
    expect(JSON.parse(byId.get("01HBBB00000000000000000005")!.props_json).sourceBlockId).toBe(
      "01HSRC00000000000000000001",
    );
    expect(JSON.parse(byId.get("01HBBB00000000000000000007")!.props_json).width).toBe(420);
    expect(byId.get("01HBBB00000000000000000008")?.plain_text).toContain("示例网站");
  });
});
