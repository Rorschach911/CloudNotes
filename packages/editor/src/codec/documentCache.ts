import type { Node } from "@tiptap/pm/model";
import type { JSONContent } from "@tiptap/react";
import type { TocHeadingItem } from "@cloudnotes/shared-types";
import { extractTocHeadings } from "./blockCodec";

// ProseMirror reuses immutable subtrees. Cache by node identity, never block ID,
// so undo, marks, pasted blocks and moves have exactly the same JSON as toJSON().
export function documentCache() {
  const cache = new WeakMap<Node, { json: JSONContent; headings: TocHeadingItem[] }>();
  let previous: TocHeadingItem[] = [];
  return (root: Node) => {
    const content: JSONContent[] = [];
    const headings: TocHeadingItem[] = [];
    root.forEach(node => {
      let entry = cache.get(node);
      if (!entry) {
        const json: JSONContent = node.toJSON();
        entry = { json, headings: extractTocHeadings(json) };
        cache.set(node, entry);
      }
      content.push(entry.json);
      for (const heading of entry.headings) headings.push(heading);
    });
    const changed = headings.length !== previous.length || headings.some((h, i) =>
      h.blockId !== previous[i].blockId || h.level !== previous[i].level || h.text !== previous[i].text);
    if (changed) previous = headings;
    const doc: JSONContent = { type: root.type.name };
    if (Object.keys(root.attrs).length) doc.attrs = root.attrs;
    if (content.length) doc.content = content;
    return { doc, headings: previous, changed };
  };
}
