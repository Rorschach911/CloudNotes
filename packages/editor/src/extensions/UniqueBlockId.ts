import { Extension } from "@tiptap/react";
import { Fragment, Slice, type Node as PMNode } from "@tiptap/pm/model";
import { Plugin, PluginKey, TextSelection } from "@tiptap/pm/state";
import { ulid } from "ulid";

export const BLOCK_ID_NODE_TYPES = [
  "paragraph",
  "heading",
  "listItem",
  "taskItem",
  "toggleBlock",
  "blockquote",
  "callout",
  "horizontalRule",
  "codeBlock",
  "mathBlock",
  "mermaidBlock",
  "table",
  "columnList",
  "column",
  "imageBlock",
  "audioBlock",
  "videoBlock",
  "pdfBlock",
  "fileBlock",
  "bookmarkBlock",
  "tocBlock",
  "syncedBlock",
  "subpageRef",
  "databaseRef",
] as const;

const BLOCK_TYPE_SET = new Set<string>(BLOCK_ID_NODE_TYPES);

/**
 * Nodes whose immediate child paragraphs represent internal cell/list text
 * rather than standalone block records (so they don't need distinct blockIds).
 */
const SKIP_CHILD_PARAGRAPH_PARENTS = new Set<string>([
  "listItem",
  "taskItem",
  "tableCell",
  "tableHeader",
]);

function stripBlockIdsInFragment(fragment: Fragment): Fragment {
  const nodes: PMNode[] = [];
  fragment.forEach((node) => {
    const nextContent =
      node.content.size > 0 ? stripBlockIdsInFragment(node.content) : node.content;
    if (BLOCK_TYPE_SET.has(node.type.name) && node.attrs && "blockId" in node.attrs) {
      nodes.push(
        node.type.create(
          { ...node.attrs, blockId: ulid() },
          nextContent,
          node.marks,
        ),
      );
    } else if (nextContent !== node.content) {
      nodes.push(node.copy(nextContent));
    } else {
      nodes.push(node);
    }
  });
  return Fragment.fromArray(nodes);
}

export interface UniqueBlockIdOptions {
  types: string[];
}

declare module "@tiptap/react" {
  interface Commands<ReturnType> {
    uniqueBlockId: {
      moveCurrentBlockUp: () => ReturnType;
      moveCurrentBlockDown: () => ReturnType;
    };
  }
}

function moveTopLevelBlock(
  direction: "up" | "down",
  state: import("@tiptap/pm/state").EditorState,
  dispatch?: (tr: import("@tiptap/pm/state").Transaction) => void,
): boolean {
  const { $from } = state.selection;
  if ($from.depth < 1) return false;

  const index = $from.index(0);
  const doc = state.doc;
  const targetIndex = direction === "up" ? index - 1 : index + 1;
  if (targetIndex < 0 || targetIndex >= doc.childCount) return false;

  const currentNode = doc.child(index);
  const currentPos = $from.before(1);
  const offsetInside = $from.pos - currentPos;

  if (!dispatch) return true;

  const tr = state.tr;
  if (direction === "up") {
    const prevNode = doc.child(targetIndex);
    const prevPos = currentPos - prevNode.nodeSize;
    tr.delete(currentPos, currentPos + currentNode.nodeSize);
    tr.insert(prevPos, currentNode);
    const nextCursor = Math.min(prevPos + offsetInside, prevPos + currentNode.nodeSize - 1);
    tr.setSelection(TextSelection.near(tr.doc.resolve(Math.max(1, nextCursor))));
  } else {
    const nextNode = doc.child(targetIndex);
    const insertPos = currentPos + nextNode.nodeSize;
    tr.delete(currentPos, currentPos + currentNode.nodeSize);
    tr.insert(insertPos, currentNode);
    const nextCursor = Math.min(insertPos + offsetInside, insertPos + currentNode.nodeSize - 1);
    tr.setSelection(TextSelection.near(tr.doc.resolve(Math.max(1, nextCursor))));
  }

  dispatch(tr.scrollIntoView());
  return true;
}

export const UniqueBlockId = Extension.create<UniqueBlockIdOptions>({
  name: "uniqueBlockId",

  addOptions() {
    return {
      types: [...BLOCK_ID_NODE_TYPES],
    };
  },

  addGlobalAttributes() {
    return [
      {
        types: this.options.types,
        attributes: {
          blockId: {
            default: null,
            parseHTML: (element) => element.getAttribute("data-block-id") || null,
            renderHTML: (attributes) => {
              if (!attributes.blockId) return {};
              return { "data-block-id": attributes.blockId };
            },
          },
        },
      },
    ];
  },

  addCommands() {
    return {
      moveCurrentBlockUp:
        () =>
        ({ state, dispatch }) =>
          moveTopLevelBlock("up", state, dispatch),
      moveCurrentBlockDown:
        () =>
        ({ state, dispatch }) =>
          moveTopLevelBlock("down", state, dispatch),
    };
  },

  addKeyboardShortcuts() {
    return {
      "Alt-ArrowUp": () => this.editor.commands.moveCurrentBlockUp(),
      "Alt-ArrowDown": () => this.editor.commands.moveCurrentBlockDown(),
    };
  },

  addProseMirrorPlugins() {
    const typeSet = new Set(this.options.types);

    return [
      new Plugin({
        key: new PluginKey("uniqueBlockId"),

        props: {
          transformPasted(slice) {
            return new Slice(
              stripBlockIdsInFragment(slice.content),
              slice.openStart,
              slice.openEnd,
            );
          },
        },

        appendTransaction(_transactions, _oldState, newState) {
          const seen = new Set<string>();
          const tr = newState.tr;
          let modified = false;

          newState.doc.descendants((node, pos, parent) => {
            if (!typeSet.has(node.type.name)) return;
            if (
              node.type.name === "paragraph" &&
              parent &&
              SKIP_CHILD_PARAGRAPH_PARENTS.has(parent.type.name)
            ) {
              return;
            }

            const existingId = node.attrs?.blockId;
            if (typeof existingId !== "string" || !existingId || seen.has(existingId)) {
              const freshId = ulid();
              seen.add(freshId);
              tr.setNodeMarkup(pos, undefined, { ...node.attrs, blockId: freshId });
              modified = true;
            } else {
              seen.add(existingId);
            }
          });

          if (!modified) return null;
          tr.setMeta("addToHistory", false);
          return tr;
        },
      }),
    ];
  },
});
