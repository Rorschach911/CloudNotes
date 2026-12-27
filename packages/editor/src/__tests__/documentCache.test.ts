import { expect, it } from "vitest";
import { Schema } from "@tiptap/pm/model";
import { documentCache } from "../codec/documentCache";

const schema = new Schema({ nodes: {
  doc: { content: "block+" },
  text: { group: "inline" },
  paragraph: { content: "inline*", group: "block" },
  heading: { content: "inline*", group: "block", attrs: { blockId: {}, level: {} } },
} });
const paragraph = (value: string) => schema.node("paragraph", null, [schema.text(value)]);
const heading = (value: string) => schema.node("heading", { blockId: "x", level: 2 }, [schema.text(value)]);

it("serializes just the edited paragraph of a 10,000-block document, including on undo", () => {
  const blocks = Array.from({ length: 10000 }, (_, i) => paragraph(String(i)));
  blocks[0] = heading("Title");
  const read = documentCache();
  const original = schema.node("doc", null, blocks);
  const before = read(original);
  const edited = blocks.slice();
  edited[5000] = paragraph("Changed");
  const doc = schema.node("doc", null, edited);
  const after = read(doc);
  expect(after.doc.content?.filter((node, i) => node !== before.doc.content?.[i])).toHaveLength(1);
  expect(JSON.stringify(after.doc)).toEqual(JSON.stringify(doc.toJSON()));
  expect(after.headings).toBe(before.headings);
  expect(after.changed).toBe(false);
  expect(read(original).doc.content?.[5000]).toBe(before.doc.content?.[5000]);
  const revised = read(schema.node("doc", null, [heading("Revised"), paragraph("ok")]));
  expect(revised.changed).toBe(true);
  expect(revised.headings[0].text).toBe("Revised");
});
