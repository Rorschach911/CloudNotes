import type { Editor } from "@tiptap/react";
import { Schema } from "@tiptap/pm/model";
import { EditorState, TextSelection, type Transaction } from "@tiptap/pm/state";
import { describe, expect, it, vi } from "vitest";
import { copyStyle, paintStyle, runEditorAction, selectedBlocks } from "../utils/editorActions";

const schema = new Schema({
  nodes: { doc: { content: "paragraph+" }, paragraph: { content: "text*" }, text: {} },
  marks: { bold: {}, link: {}, italic: {} },
});

function fakeEditor() {
  const doc = schema.node("doc", null, ["a", "b", "c", "d"].map((text, i) =>
    schema.node("paragraph", null, schema.text(text, [schema.mark(i ? "italic" : "bold"), schema.mark("link")]))));
  let state = EditorState.create({ doc, schema, selection: TextSelection.create(doc, 4, 8) });
  return {
    isEditable: true,
    get state() { return state; },
    view: { dispatch(tx: Transaction) { state = state.apply(tx); }, focus: vi.fn() },
  } as unknown as Editor;
}

describe("selected block actions", () => {
  it.each([["duplicate", "abcbcd"], ["delete", "ad"], ["up", "bcad"], ["down", "adbc"]] as const)(
    "%s applies to a contiguous multi-block range", (action, expected) => {
      const editor = fakeEditor();
      expect(selectedBlocks(editor)).toMatchObject({ first: 1, last: 2 });
      expect(runEditorAction(editor, action)).toBe(true);
      expect(editor.state.doc.textContent).toBe(expected);
    },
  );
  it("copies visual marks without removing or copying hyperlinks", () => {
    const editor = fakeEditor();
    const select = (from: number, to: number) =>
      editor.view.dispatch(editor.state.tr.setSelection(TextSelection.create(editor.state.doc, from, to)));
    select(1, 2);
    const style = copyStyle(editor);
    expect(style.map(m => m.type.name)).toEqual(["bold"]);
    select(4, 5);
    paintStyle(editor, style);
    expect(editor.state.doc.nodeAt(4)?.marks.map(m => m.type.name)).toEqual(["bold", "link"]);
  });
});
