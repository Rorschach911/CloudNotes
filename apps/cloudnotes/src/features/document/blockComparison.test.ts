import { describe, expect, it } from "vitest";
import type { BlockRecord } from "@cloudnotes/shared-types";
import { conflictSource, mergeMutations, repairOrphans, snapshotChanges } from "./blockComparison";

function block(id: string, text: string, hlc: string, parent_id: string | null = null): BlockRecord {
  return { id, plain_text: text, hlc, page_id: "note", parent_id, order_key: "V" + id,
    block_type: "paragraph", props_json: "{}", content_json: JSON.stringify([{ type: "text", text }]),
    is_deleted: false, created_at: 0, updated_at: 0 };
}

describe("per-block comparison", () => {
  const base = [block("a", "first", "1"), block("b", "second", "2")];
  const current = [block("a", "peer", "3"), base[1]];
  const edits = snapshotChanges(base, [block("a", "mine", "1"), block("b", "more", "2")]);
  const versions = { a: "1", b: "2" };

  it("requires explicit choices and preserves remote text on a disjoint edit", () => {
    expect(() => mergeMutations(edits, current, versions, {}, () => "x")).toThrow();
    const patch = mergeMutations(edits, current, versions, { a: "remote" }, () => "x");
    expect(patch.mutations).toEqual([edits[1]]);
    expect(patch.expected_hlcs).toEqual({ a: "3", b: "2" });
  });

  it("retains both texts as siblings and guards the original version at commit", () => {
    const patch = mergeMutations(edits, current, versions, { a: "both" }, () => "x");
    expect(patch.expected_hlcs).toEqual({ a: "3", b: "2", x: null });
    expect(patch.mutations[0]).toMatchObject({ id: "x", plain_text: "mine", parent_id: null });
    expect(patch.mutations[1]).toEqual(edits[1]);
  });

  it("distinguishes movement, removal and formatting changes", () => {
    expect(snapshotChanges(base, [{ ...base[0], order_key: "X" }]).map(m => m.kind))
      .toEqual(["move_block", "delete_block"]);
    expect(snapshotChanges(base, [{ ...base[0], props_json: '{"color":"red"}' }, base[1]])[0].kind)
      .toBe("upsert_block");
  });

  it("restores the source formatting only for the referenced page and block", () => {
    const source = { ...base[0], props_json: '{"language":"js"}', block_type: "code_block" };
    const warning = { ...block("warning", "warning", "6"), block_type: "callout",
      props_json: JSON.stringify({ sourceBlock: source, sourceHlc: source.hlc, conflictOf: source.id }) };
    expect(conflictSource(warning, "a")).toMatchObject({ id: "a", props_json: source.props_json });
    expect(() => conflictSource(warning, "b")).toThrow();
    expect(() => conflictSource({ ...warning, page_id: "other" }, "a")).toThrow();
  });

  it("offers to move concurrent children to the root without losing their descendants", () => {
    const tree = [...base, block("c", "child", "3", "a"), block("d", "inner", "4", "c")];
    const fix = repairOrphans(tree, [{ kind: "delete_block", id: "a" }]);
    expect(fix.count).toBe(1);
    expect(fix.versions).toEqual({ c: "3" });
    expect(fix.mutations[1]).toMatchObject({ kind: "move_block", id: "c", new_parent_id: null });
  });
});
