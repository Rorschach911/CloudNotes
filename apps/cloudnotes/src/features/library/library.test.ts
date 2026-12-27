import { expect, it } from "vitest";
import type { AttachmentMeta, PageNode } from "@cloudnotes/shared-types";
import { selectionTree, summarizeFiles } from "./library";

it("counts file references separately from unique encrypted payloads", () => {
  const files = ["a", "b", "a", "a"].map(blob_id => ({ blob_id, size_bytes: 12 } as AttachmentMeta));
  const result = summarizeFiles(files);
  expect(result).toMatchObject({ unique: 24, logical: 48, duplicates: 2 });
  expect(result.counts.get("a")).toBe(3);
});

it("does not move a subtree twice or let hidden descendants become move targets", () => {
  const pages = ["a", "b", "c", "other"].map((id, i) => ({
    id, parent_id: [null, "a", "b", null][i],
  } as PageNode));
  const tree = selectionTree(pages, new Set(["a", "b"]));
  expect(tree.roots).toEqual([pages[0]]);
  expect(tree.targets).toEqual([pages[3]]);
  expect(tree.total).toBe(3);
});
