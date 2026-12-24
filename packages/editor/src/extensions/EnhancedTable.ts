import Table from "@tiptap/extension-table";
import TableCell from "@tiptap/extension-table-cell";
import TableHeader from "@tiptap/extension-table-header";
import TableRow from "@tiptap/extension-table-row";
import { ReactNodeViewRenderer } from "@tiptap/react";
import { Plugin, PluginKey } from "@tiptap/pm/state";
import { getHighlightBgVar } from "@cloudnotes/ui";
import {
  parseClipboardToTableData,
  tableDataToTiptapNode,
} from "../utils/tableClipboard";
import { EnhancedTableView } from "./EnhancedTableView";

const cellExtraAttributes = {
  align: {
    default: "left",
    parseHTML: (el: HTMLElement) =>
      el.getAttribute("data-align") || el.style.textAlign || "left",
    renderHTML: (attrs: Record<string, unknown>) => {
      const align = attrs.align as string | undefined;
      if (!align || align === "left") return {};
      return {
        "data-align": align,
        style: `text-align: ${align};`,
      };
    },
  },
  bgColor: {
    default: null,
    parseHTML: (el: HTMLElement) => el.getAttribute("data-bg-color") || null,
    renderHTML: (attrs: Record<string, unknown>) => {
      const bgColor = attrs.bgColor as string | null | undefined;
      if (!bgColor || bgColor === "default") return {};
      const bgVar = getHighlightBgVar(bgColor);
      return {
        "data-bg-color": bgColor,
        style: bgVar ? `background-color: ${bgVar};` : undefined,
      };
    },
  },
};

export const EnhancedTableCell = TableCell.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      ...cellExtraAttributes,
    };
  },
});

export const EnhancedTableHeader = TableHeader.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      ...cellExtraAttributes,
    };
  },
});

export const EnhancedTableRow = TableRow;

export const EnhancedTable = Table.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      hasHeaderRow: {
        default: true,
        parseHTML: (el) => el.getAttribute("data-has-header-row") !== "false",
        renderHTML: (attrs) => ({
          "data-has-header-row": String(Boolean(attrs.hasHeaderRow)),
        }),
      },
      hasHeaderCol: {
        default: false,
        parseHTML: (el) => el.getAttribute("data-has-header-col") === "true",
        renderHTML: (attrs) => ({
          "data-has-header-col": String(Boolean(attrs.hasHeaderCol)),
        }),
      },
      colWidths: {
        default: [160, 160, 160],
        parseHTML: (el) => {
          const raw = el.getAttribute("data-col-widths");
          if (!raw) return [160, 160, 160];
          try {
            const parsed = JSON.parse(raw);
            return Array.isArray(parsed) ? parsed : [160, 160, 160];
          } catch {
            return [160, 160, 160];
          }
        },
        renderHTML: (attrs) => ({
          "data-col-widths": JSON.stringify(attrs.colWidths ?? []),
        }),
      },
    };
  },

  addKeyboardShortcuts() {
    return {
      Tab: () => {
        if (!this.editor.isActive("table")) return false;
        // Try moving to next cell; if already on the very last cell, append a new row and move into it!
        if (this.editor.commands.goToNextCell()) {
          return true;
        }
        return this.editor
          .chain()
          .addRowAfter()
          .goToNextCell()
          .run();
      },
      "Shift-Tab": () => {
        if (!this.editor.isActive("table")) return false;
        return this.editor.commands.goToPreviousCell();
      },
    };
  },

  addProseMirrorPlugins() {
    const parentPlugins = this.parent?.() ?? [];
    const editorRef = this.editor;

    const excelPastePlugin = new Plugin({
      key: new PluginKey("enhancedTableExcelPaste"),
      props: {
        handlePaste(_view, event) {
          if (!editorRef.isEditable) return false;
          // Do not hijack pastes inside a code block
          if (editorRef.isActive("codeBlock")) return false;

          const clipboard = event.clipboardData;
          if (!clipboard) return false;

          const html = clipboard.getData("text/html");
          const text = clipboard.getData("text/plain");
          const parsed = parseClipboardToTableData({ html, text });
          if (!parsed) return false;

          event.preventDefault();
          const tableNode = tableDataToTiptapNode(parsed);
          editorRef.chain().focus().insertContent(tableNode).run();
          return true;
        },
      },
    });

    return [...parentPlugins, excelPastePlugin];
  },

  addNodeView() {
    return ReactNodeViewRenderer(EnhancedTableView);
  },
}).configure({
  resizable: false,
  allowTableNodeSelection: true,
});
