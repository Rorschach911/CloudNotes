import type { EnhancedTableCell, EnhancedTableData } from "@cloudnotes/shared-types";
import type { JSONContent } from "@tiptap/react";
import { ulid } from "ulid";

const DEFAULT_COL_WIDTH = 160;

/**
 * Parses Excel / WPS / Google Sheets TSV clipboard text into `EnhancedTableData`.
 * Supports RFC-4180 style double-quoted cells (with embedded newlines, tabs, and `""` escapes).
 * Returns `null` if input does not look like a tabular TSV grid (needs at least 2 columns or 2 rows with tabs).
 */
export function parseTsvToTableData(raw: string): EnhancedTableData | null {
  if (!raw || !raw.includes("\t")) return null;

  const normalized = raw.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  // Trim trailing single newline added by Excel/WPS copy
  const trimmed = normalized.endsWith("\n") ? normalized.slice(0, -1) : normalized;
  if (!trimmed.trim()) return null;

  const rows: string[][] = [];
  let currentRow: string[] = [];
  let currentCell = "";
  let inQuotes = false;

  for (let i = 0; i < trimmed.length; i++) {
    const ch = trimmed[i];
    if (inQuotes) {
      if (ch === '"') {
        if (trimmed[i + 1] === '"') {
          currentCell += '"';
          i++;
        } else {
          inQuotes = false;
        }
      } else {
        currentCell += ch;
      }
    } else if (ch === '"' && currentCell.length === 0) {
      inQuotes = true;
    } else if (ch === "\t") {
      currentRow.push(currentCell);
      currentCell = "";
    } else if (ch === "\n") {
      currentRow.push(currentCell);
      rows.push(currentRow);
      currentRow = [];
      currentCell = "";
    } else {
      currentCell += ch;
    }
  }
  currentRow.push(currentCell);
  rows.push(currentRow);

  // Drop empty trailing lines that have only one empty cell
  while (rows.length > 1 && rows[rows.length - 1].length === 1 && rows[rows.length - 1][0] === "") {
    rows.pop();
  }

  const maxCols = rows.reduce((max, r) => Math.max(max, r.length), 0);
  if (maxCols < 2 || rows.length < 1) return null;

  const tableRows: EnhancedTableCell[][] = rows.map((row) => {
    const padded = [...row];
    while (padded.length < maxCols) padded.push("");
    return padded.map((cellText) => ({
      align: "left",
      bgColor: null,
      content: textToCellParagraphs(cellText),
    }));
  });

  return {
    hasHeaderRow: rows.length > 1,
    hasHeaderCol: false,
    colWidths: Array.from({ length: maxCols }, () => DEFAULT_COL_WIDTH),
    rows: tableRows,
  };
}

/**
 * Parses HTML clipboard content containing a `<table>` (e.g., from Excel, WPS, Notion, web pages)
 * into `EnhancedTableData`. Works in both DOM browser environments and Node/Vitest (via regex fallback).
 */
export function parseHtmlTableToTableData(html: string): EnhancedTableData | null {
  if (!html || !/<table[\s>]/i.test(html)) return null;

  if (typeof DOMParser !== "undefined") {
    const doc = new DOMParser().parseFromString(html, "text/html");
    const tableEl = doc.querySelector("table");
    if (!tableEl) return null;

    const trEls = Array.from(tableEl.querySelectorAll("tr"));
    if (trEls.length === 0) return null;

    let hasHeaderRow = false;
    const rawRows: EnhancedTableCell[][] = [];

    for (let r = 0; r < trEls.length; r++) {
      const tr = trEls[r];
      const cellEls = Array.from(tr.querySelectorAll(":scope > th, :scope > td"));
      if (cellEls.length === 0) continue;

      if (r === 0 && (tr.closest("thead") !== null || cellEls.every((el) => el.tagName === "TH"))) {
        hasHeaderRow = true;
      }

      const cells: EnhancedTableCell[] = [];
      for (const el of cellEls) {
        const alignAttr = (el.getAttribute("align") || (el as HTMLElement).style?.textAlign || "").toLowerCase();
        const align: "left" | "center" | "right" =
          alignAttr === "center" || alignAttr === "right" ? alignAttr : "left";
        const text = (el.textContent ?? "").replace(/\u00a0/g, " ").trim();
        const colspan = Math.max(1, parseInt(el.getAttribute("colspan") || "1", 10) || 1);
        cells.push({
          align,
          bgColor: null,
          content: textToCellParagraphs(text),
        });
        for (let c = 1; c < colspan; c++) {
          cells.push({
            align: "left",
            bgColor: null,
            content: textToCellParagraphs(""),
          });
        }
      }
      rawRows.push(cells);
    }

    if (rawRows.length === 0) return null;
    const maxCols = rawRows.reduce((m, row) => Math.max(m, row.length), 0);
    if (maxCols === 0) return null;

    for (const row of rawRows) {
      while (row.length < maxCols) {
        row.push({ align: "left", bgColor: null, content: textToCellParagraphs("") });
      }
    }

    return {
      hasHeaderRow: hasHeaderRow || rawRows.length > 1,
      hasHeaderCol: false,
      colWidths: Array.from({ length: maxCols }, () => DEFAULT_COL_WIDTH),
      rows: rawRows,
    };
  }

  // Regex fallback for non-DOM test environments
  const rowMatches = [...html.matchAll(/<tr[^>]*>([\s\S]*?)<\/tr>/gi)];
  if (rowMatches.length === 0) return null;

  let hasHeaderRow = false;
  const parsedRows: EnhancedTableCell[][] = [];

  for (let r = 0; r < rowMatches.length; r++) {
    const cellMatches = [...rowMatches[r][1].matchAll(/<(th|td)([^>]*)>([\s\S]*?)<\/\1>/gi)];
    if (cellMatches.length === 0) continue;
    if (r === 0 && cellMatches.every((m) => m[1].toLowerCase() === "th")) {
      hasHeaderRow = true;
    }
    const row: EnhancedTableCell[] = cellMatches.map((m) => {
      const attrs = m[2] ?? "";
      const alignMatch = attrs.match(/text-align\s*:\s*(left|center|right)|align=["']?(left|center|right)/i);
      const align = ((alignMatch?.[1] || alignMatch?.[2] || "left").toLowerCase()) as
        | "left"
        | "center"
        | "right";
      const cleanText = m[3]
        .replace(/<br\s*\/?>/gi, "\n")
        .replace(/<[^>]+>/g, "")
        .replace(/&nbsp;/g, " ")
        .replace(/&amp;/g, "&")
        .replace(/&lt;/g, "<")
        .replace(/&gt;/g, ">")
        .replace(/&quot;/g, '"')
        .trim();
      return {
        align,
        bgColor: null,
        content: textToCellParagraphs(cleanText),
      };
    });
    parsedRows.push(row);
  }

  if (parsedRows.length === 0) return null;
  const maxCols = parsedRows.reduce((m, row) => Math.max(m, row.length), 0);
  for (const row of parsedRows) {
    while (row.length < maxCols) {
      row.push({ align: "left", bgColor: null, content: textToCellParagraphs("") });
    }
  }

  return {
    hasHeaderRow: hasHeaderRow || parsedRows.length > 1,
    hasHeaderCol: false,
    colWidths: Array.from({ length: maxCols }, () => DEFAULT_COL_WIDTH),
    rows: parsedRows,
  };
}

/**
 * Unified clipboard parser prioritizing HTML `<table>` when present, falling back to Excel/WPS TSV.
 */
export function parseClipboardToTableData(opts: {
  html?: string | null;
  text?: string | null;
}): EnhancedTableData | null {
  if (opts.html && /<table[\s>]/i.test(opts.html)) {
    const fromHtml = parseHtmlTableToTableData(opts.html);
    if (fromHtml) return fromHtml;
  }
  if (opts.text) {
    return parseTsvToTableData(opts.text);
  }
  return null;
}

function textToCellParagraphs(text: string): JSONContent[] {
  const lines = text.split("\n");
  return lines.map((line) =>
    line.length > 0
      ? { type: "paragraph", content: [{ type: "text", text: line }] }
      : { type: "paragraph" },
  );
}

/**
 * Converts `EnhancedTableData` into a TipTap `table` JSON node.
 */
export function tableDataToTiptapNode(data: EnhancedTableData, blockId?: string): JSONContent {
  const rows = data.rows.length > 0 ? data.rows : createEmptyTableData(3, 3).rows;
  const colCount = rows.reduce((m, r) => Math.max(m, r.length), 1);
  const colWidths = Array.from({ length: colCount }, (_, idx) => data.colWidths?.[idx] ?? DEFAULT_COL_WIDTH);

  return {
    type: "table",
    attrs: {
      blockId: blockId ?? ulid(),
      hasHeaderRow: Boolean(data.hasHeaderRow),
      hasHeaderCol: Boolean(data.hasHeaderCol),
      colWidths,
    },
    content: rows.map((row, rowIndex) => ({
      type: "tableRow",
      content: Array.from({ length: colCount }, (_, colIndex) => {
        const cell = row[colIndex] ?? { align: "left", bgColor: null, content: [] };
        const isHeader =
          (data.hasHeaderRow && rowIndex === 0) || (data.hasHeaderCol && colIndex === 0);
        const contentNodes =
          Array.isArray(cell.content) && cell.content.length > 0
            ? (cell.content as JSONContent[])
            : [{ type: "paragraph" }];

        return {
          type: isHeader ? "tableHeader" : "tableCell",
          attrs: {
            colspan: 1,
            rowspan: 1,
            colwidth: [colWidths[colIndex]],
            align: cell.align ?? "left",
            bgColor: cell.bgColor ?? null,
          },
          content: contentNodes,
        };
      }),
    })),
  };
}

/**
 * Extracts `EnhancedTableData` from a TipTap `table` JSON node.
 */
export function tiptapNodeToTableData(node: JSONContent): EnhancedTableData {
  const rowNodes = (node.content ?? []).filter((n) => n.type === "tableRow");
  const hasHeaderRow = Boolean(node.attrs?.hasHeaderRow ?? rowNodes[0]?.content?.every((c) => c.type === "tableHeader"));
  const hasHeaderCol = Boolean(node.attrs?.hasHeaderCol ?? false);

  const maxCols = rowNodes.reduce((m, r) => Math.max(m, r.content?.length ?? 0), 0);
  const attrColWidths = Array.isArray(node.attrs?.colWidths) ? (node.attrs.colWidths as number[]) : [];

  const colWidths: number[] = Array.from({ length: maxCols }, (_, colIndex) => {
    if (typeof attrColWidths[colIndex] === "number" && attrColWidths[colIndex] > 0) {
      return attrColWidths[colIndex];
    }
    const firstRowCell = rowNodes[0]?.content?.[colIndex];
    const cw = firstRowCell?.attrs?.colwidth;
    if (Array.isArray(cw) && typeof cw[0] === "number" && cw[0] > 0) {
      return cw[0];
    }
    return DEFAULT_COL_WIDTH;
  });

  const rows: EnhancedTableCell[][] = rowNodes.map((rowNode) => {
    const cells = (rowNode.content ?? []).map((cellNode): EnhancedTableCell => {
      const alignRaw = cellNode.attrs?.align;
      const align: "left" | "center" | "right" =
        alignRaw === "center" || alignRaw === "right" ? alignRaw : "left";
      return {
        align,
        bgColor: (cellNode.attrs?.bgColor as string | null | undefined) ?? null,
        content: cellNode.content ?? [{ type: "paragraph" }],
      };
    });
    while (cells.length < maxCols) {
      cells.push({ align: "left", bgColor: null, content: [{ type: "paragraph" }] });
    }
    return cells;
  });

  return {
    hasHeaderRow,
    hasHeaderCol,
    colWidths,
    rows,
  };
}

export function createEmptyTableData(rowCount = 3, colCount = 3): EnhancedTableData {
  return {
    hasHeaderRow: true,
    hasHeaderCol: false,
    colWidths: Array.from({ length: colCount }, () => DEFAULT_COL_WIDTH),
    rows: Array.from({ length: rowCount }, () =>
      Array.from({ length: colCount }, () => ({
        align: "left" as const,
        bgColor: null,
        content: [{ type: "paragraph" }],
      })),
    ),
  };
}
