import { Extension } from "@tiptap/react";
import { Plugin } from "@tiptap/pm/state";
import { nextTaskDue, taskSchedule } from "../utils/taskSchedule";

export const TaskScheduling = Extension.create({
  name: "taskScheduling",
  addGlobalAttributes() {
    const field = { default: null, keepOnSplit: false, rendered: false };
    return [{ types: ["taskItem"], attributes: { dueAt: field, repeat: field, remindMinutes: field } }];
  },
  addProseMirrorPlugins() {
    return [new Plugin({
      appendTransaction(transactions, before, after) {
        if (!transactions.some(tx => tx.docChanged)) return null;
        const tr = after.tr;
        after.doc.descendants((node, pos) => {
          if (node.type.name !== "taskItem" || !node.attrs.checked || !node.attrs.repeat) return;
          if (pos >= before.doc.content.size) return;
          const previous = before.doc.nodeAt(pos);
          if (previous?.attrs.blockId !== node.attrs.blockId || previous?.attrs.checked !== false) return;
          const { dueAt, repeat } = taskSchedule(node.attrs);
          if (dueAt && repeat) {
            tr.setNodeMarkup(pos, undefined, { ...node.attrs, checked: false, dueAt: nextTaskDue(dueAt, repeat) });
          }
        });
        return tr.docChanged ? tr : null;
      },
    })];
  },
});
