import type { Editor } from "@tiptap/react";
import type { Mark } from "@tiptap/pm/model";
import { Selection } from "@tiptap/pm/state";

export type EditorAction = "duplicate" | "up" | "down" | "todo" | "heading";
export type EditorShortcuts = Partial<Record<EditorAction, string>>;

/** Treat structural containers (lists, tables, columns) as indivisible blocks. */
export function selectedBlocks(editor: Editor) {
  const { selection, doc } = editor.state;
  const first = Math.min(selection.$from.index(0), doc.childCount - 1);
  const last = Math.max(first, selection.$to.index(0) - (selection.$to.depth === 0 ? 1 : 0));
  let from = 0;
  let to = 0;
  doc.forEach((node, offset, index) => {
    if (index === first) from = offset;
    if (index === last) to = offset + node.nodeSize;
  });
  return { first, last, from, to };
}

export function runEditorAction(editor: Editor, action: EditorAction | "delete") {
  if (!editor.isEditable) return false;
  if (action === "todo") return editor.chain().focus().toggleTaskList().run();
  if (action === "heading") return editor.chain().focus().toggleHeading({ level: 2 }).run();
  const { first, last, from, to } = selectedBlocks(editor);
  const { tr, doc } = editor.state;
  const blocks = doc.slice(from, to).content;
  let target = from;
  if (action === "delete") {
    tr.delete(from, to);
  } else if (action === "duplicate") {
    // UniqueBlockId gives every duplicate, including nested children, fresh IDs.
    target = to;
    tr.insert(target, blocks);
  } else if (action === "up" || action === "down") {
    const adjacent = doc.maybeChild(action === "up" ? first - 1 : last + 1);
    if (!adjacent) return false;
    target += adjacent.nodeSize * (action === "up" ? -1 : 1);
    tr.delete(from, to).insert(target, blocks);
  } else {
    return false;
  }
  const start = tr.doc.resolve(Math.min(target, tr.doc.content.size));
  tr.setSelection(Selection.near(start));
  editor.view.dispatch(tr.scrollIntoView());
  editor.view.focus();
  return true;
}

const styleMarks = ["bold", "italic", "strike", "underline", "highlight", "textStyle"];

export function copyStyle(editor: Editor): readonly Mark[] {
  const { doc, selection } = editor.state;
  let style: Mark[] | undefined;
  doc.nodesBetween(selection.from, selection.to, node => {
    if (node.isText && !style) style = node.marks.filter(m => styleMarks.includes(m.type.name));
  });
  return style ?? [];
}

export function paintStyle(editor: Editor, style: readonly Mark[]) {
  const { tr, selection, schema } = editor.state;
  for (const name of styleMarks) {
    const type = schema.marks[name];
    if (type) tr.removeMark(selection.from, selection.to, type);
  }
  for (const mark of style) tr.addMark(selection.from, selection.to, mark);
  editor.view.dispatch(tr);
  editor.view.focus();
}
