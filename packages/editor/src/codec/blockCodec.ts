import type {
  BlockRecord,
  EnhancedTableData,
  TocHeadingItem,
} from "@cloudnotes/shared-types";
import type { JSONContent } from "@tiptap/react";
import { isUploadedVideo, videoAttachment } from "../utils/media";
import { taskSchedule } from "../utils/taskSchedule";
import { ulid } from "ulid";
import { compareOrderKeys, generateOrderKeyBetween } from "../utils/fractionalIndex";
import {
  createEmptyTableData,
  tableDataToTiptapNode,
  tiptapNodeToTableData,
} from "../utils/tableClipboard";

export interface BlockSnapshot {
  id: string;
  parent_id: string | null;
  order_key: string;
  block_type: string;
  props_json: string;
  content_json: string;
  plain_text: string;
}

function safeParseJson<T>(raw: string | null | undefined, fallback: T): T {
  if (!raw) return fallback;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

function stableStringify(obj: Record<string, unknown>): string {
  const clean: Record<string, unknown> = {};
  for (const key of Object.keys(obj).sort()) {
    const val = obj[key];
    if (val !== undefined) {
      clean[key] = val;
    }
  }
  return JSON.stringify(clean);
}

/**
 * Extracts readable plain text from any TipTap JSON node or inline content array,
 * covering paragraphs, headings, inline links/refs/math, tables, callouts, code, math, mermaid, and media.
 */
export function extractPlainText(nodeOrNodes: JSONContent | JSONContent[] | null | undefined): string {
  if (!nodeOrNodes) return "";
  if (Array.isArray(nodeOrNodes)) {
    return nodeOrNodes.map((n) => extractPlainText(n)).join("");
  }

  const node = nodeOrNodes;
  switch (node.type) {
    case "text":
      return node.text ?? "";
    case "hardBreak":
      return "\n";
    case "pageLink":
      return String(node.attrs?.label || node.attrs?.targetPageId || "");
    case "blockRef":
      return String(node.attrs?.label || node.attrs?.targetBlockId || "");
    case "inlineMath":
      return String(node.attrs?.latex || "");
    case "mathBlock":
      return String(node.attrs?.latex || "");
    case "mermaidBlock":
      return String(node.attrs?.code || "");
    case "codeBlock": {
      const code = (node.content ?? []).map((c) => extractPlainText(c)).join("");
      const caption = node.attrs?.caption ? String(node.attrs.caption) : "";
      return caption ? `${code}\n${caption}`.trim() : code;
    }
    case "table": {
      const rows = (node.content ?? []).filter((r) => r.type === "tableRow");
      return rows
        .map((row) =>
          (row.content ?? [])
            .map((cell) =>
              (cell.content ?? [])
                .map((p) => extractPlainText(p))
                .join(" ")
                .trim(),
            )
            .join("\t"),
        )
        .join("\n")
        .trim();
    }
    case "toggleBlock": {
      const summary = String(node.attrs?.summary || "");
      const body = (node.content ?? [])
        .map((c) => extractPlainText(c))
        .filter(Boolean)
        .join("\n");
      return [summary, body].filter(Boolean).join("\n").trim();
    }
    case "callout":
    case "blockquote":
    case "syncedBlock":
    case "column":
    case "columnList":
    case "doc": {
      return (node.content ?? [])
        .map((c) => extractPlainText(c))
        .filter(Boolean)
        .join("\n")
        .trim();
    }
    case "imageBlock":
    case "audioBlock":
    case "videoBlock":
    case "pdfBlock": {
      const parts = [node.attrs?.title, node.attrs?.caption].filter(
        (v): v is string => typeof v === "string" && v.trim().length > 0,
      );
      return parts.join(" ");
    }
    case "fileBlock":
      return String(node.attrs?.originalName || "");
    case "bookmarkBlock": {
      const parts = [node.attrs?.title, node.attrs?.description, node.attrs?.url].filter(
        (v): v is string => typeof v === "string" && v.trim().length > 0,
      );
      return parts.join(" ");
    }
    case "subpageRef":
      return String(node.attrs?.title || node.attrs?.targetPageId || "");
    case "databaseRef":
      return String(node.attrs?.title || node.attrs?.databaseId || "");
    case "horizontalRule":
    case "tocBlock":
      return "";
    default: {
      if (!node.content || node.content.length === 0) return "";
      return node.content.map((c) => extractPlainText(c)).join("");
    }
  }
}

/**
 * Extracts all H1-H3 headings in document order for the right-side floating TOC inspector & TOC block.
 */
export function extractTocHeadings(doc: JSONContent | null | undefined): TocHeadingItem[] {
  const headings: TocHeadingItem[] = [];
  if (!doc) return headings;

  const visit = (node: JSONContent) => {
    if (node.type === "heading") {
      const rawLevel = Number(node.attrs?.level ?? 1);
      const level = (rawLevel >= 1 && rawLevel <= 3 ? rawLevel : 1) as 1 | 2 | 3;
      const blockId = String(node.attrs?.blockId ?? "");
      const text = extractPlainText(node).trim();
      headings.push({ blockId, level, text });
    }
    if (Array.isArray(node.content)) {
      for (const child of node.content) {
        visit(child);
      }
    }
  };

  visit(doc);
  return headings;
}

// ---------------------------------------------------------------------------
// BlockRecord[] -> TipTap JSONContent
// ---------------------------------------------------------------------------

interface TreeBlock {
  record: BlockRecord;
  children: TreeBlock[];
}

function buildBlockTree(blocks: BlockRecord[]): TreeBlock[] {
  const active = blocks.filter((b) => !b.is_deleted);
  const byId = new Map<string, TreeBlock>();
  for (const record of active) {
    byId.set(record.id, { record, children: [] });
  }

  const roots: TreeBlock[] = [];
  for (const record of active) {
    const node = byId.get(record.id)!;
    if (record.parent_id && byId.has(record.parent_id) && record.parent_id !== record.id) {
      byId.get(record.parent_id)!.children.push(node);
    } else {
      roots.push(node);
    }
  }

  const sortRecursive = (list: TreeBlock[]) => {
    list.sort((a, b) => {
      const cmp = compareOrderKeys(a.record.order_key, b.record.order_key);
      return cmp !== 0 ? cmp : a.record.id.localeCompare(b.record.id);
    });
    for (const item of list) {
      if (item.children.length > 0) {
        sortRecursive(item.children);
      }
    }
  };

  sortRecursive(roots);
  return roots;
}

function parseInlineContent(contentJson: string): JSONContent[] | undefined {
  const parsed = safeParseJson<unknown>(contentJson, []);
  if (Array.isArray(parsed) && parsed.length > 0) {
    return parsed as JSONContent[];
  }
  return undefined;
}

function convertSiblingsToTiptap(siblings: TreeBlock[]): JSONContent[] {
  const out: JSONContent[] = [];
  let i = 0;

  while (i < siblings.length) {
    const bt = siblings[i].record.block_type;

    if (bt === "bullet_list_item") {
      const items: JSONContent[] = [];
      while (i < siblings.length && siblings[i].record.block_type === "bullet_list_item") {
        items.push(convertListItem(siblings[i], "listItem"));
        i++;
      }
      out.push({ type: "bulletList", content: items });
      continue;
    }

    if (bt === "ordered_list_item") {
      const firstProps = safeParseJson<Record<string, unknown>>(siblings[i].record.props_json, {});
      const start = typeof firstProps.start === "number" ? firstProps.start : 1;
      const items: JSONContent[] = [];
      while (i < siblings.length && siblings[i].record.block_type === "ordered_list_item") {
        items.push(convertListItem(siblings[i], "listItem"));
        i++;
      }
      out.push({ type: "orderedList", attrs: { start }, content: items });
      continue;
    }

    if (bt === "todo_item") {
      const items: JSONContent[] = [];
      while (i < siblings.length && siblings[i].record.block_type === "todo_item") {
        items.push(convertListItem(siblings[i], "taskItem"));
        i++;
      }
      out.push({ type: "taskList", content: items });
      continue;
    }

    out.push(convertSingleBlock(siblings[i]));
    i++;
  }

  return out;
}

function convertListItem(node: TreeBlock, tiptapType: "listItem" | "taskItem"): JSONContent {
  const props = safeParseJson<Record<string, unknown>>(node.record.props_json, {});
  const inline = parseInlineContent(node.record.content_json);
  const paragraphNode: JSONContent = inline
    ? { type: "paragraph", content: inline }
    : { type: "paragraph" };

  const childBlocks = node.children.length > 0 ? convertSiblingsToTiptap(node.children) : [];
  const attrs: Record<string, unknown> = {
    blockId: node.record.id,
    textColor: props.textColor ?? null,
    bgColor: props.bgColor ?? null,
  };
  if (tiptapType === "taskItem") {
    attrs.checked = Boolean(props.checked);
    Object.assign(attrs, taskSchedule(props));
  }

  return {
    type: tiptapType,
    attrs,
    content: [paragraphNode, ...childBlocks],
  };
}

function ensureNonEmptyContainer(children: JSONContent[]): JSONContent[] {
  return children.length > 0 ? children : [{ type: "paragraph", attrs: { blockId: ulid() } }];
}

function convertSingleBlock(tree: TreeBlock): JSONContent {
  const { record, children } = tree;
  const props = safeParseJson<Record<string, unknown>>(record.props_json, {});
  const blockId = record.id;

  switch (record.block_type) {
    case "paragraph": {
      const inline = parseInlineContent(record.content_json);
      return {
        type: "paragraph",
        attrs: {
          blockId,
          textColor: props.textColor ?? null,
          bgColor: props.bgColor ?? null,
          textAlign: props.align ?? null,
        },
        ...(inline ? { content: inline } : {}),
      };
    }

    case "heading": {
      const inline = parseInlineContent(record.content_json);
      const rawLevel = Number(props.level ?? 1);
      const level = rawLevel >= 1 && rawLevel <= 3 ? rawLevel : 1;
      return {
        type: "heading",
        attrs: {
          blockId,
          level,
          isToggleable: Boolean(props.isToggleable),
          collapsed: Boolean(props.collapsed),
          textColor: props.textColor ?? null,
          bgColor: props.bgColor ?? null,
          textAlign: props.align ?? null,
        },
        ...(inline ? { content: inline } : {}),
      };
    }

    case "toggle": {
      const childNodes = ensureNonEmptyContainer(convertSiblingsToTiptap(children));
      return {
        type: "toggleBlock",
        attrs: {
          blockId,
          summary: String(props.summary ?? ""),
          collapsed: Boolean(props.collapsed),
        },
        content: childNodes,
      };
    }

    case "quote": {
      const childNodes =
        children.length > 0
          ? convertSiblingsToTiptap(children)
          : [
              {
                type: "paragraph",
                attrs: { blockId: ulid() },
                ...(parseInlineContent(record.content_json)
                  ? { content: parseInlineContent(record.content_json) }
                  : {}),
              },
            ];
      return {
        type: "blockquote",
        attrs: {
          blockId,
          borderColor: props.borderColor ?? null,
          textColor: props.textColor ?? null,
          bgColor: props.bgColor ?? null,
        },
        content: ensureNonEmptyContainer(childNodes),
      };
    }

    case "callout": {
      const childNodes =
        children.length > 0
          ? convertSiblingsToTiptap(children)
          : [
              {
                type: "paragraph",
                attrs: { blockId: ulid() },
                ...(parseInlineContent(record.content_json)
                  ? { content: parseInlineContent(record.content_json) }
                  : {}),
              },
            ];
      return {
        type: "callout",
        attrs: {
          blockId,
          ...(props.conflictOf ? { conflict: props } : {}),
          icon: String(props.icon ?? "💡"),
          bgColor: String(props.bgColor ?? "blue"),
          borderColor: props.borderColor ?? null,
        },
        content: ensureNonEmptyContainer(childNodes),
      };
    }

    case "divider":
      return {
        type: "horizontalRule",
        attrs: { blockId },
      };

    case "code_block": {
      const parsed = safeParseJson<unknown>(record.content_json, []);
      let codeText = "";
      if (typeof parsed === "string") {
        codeText = parsed;
      } else if (Array.isArray(parsed)) {
        codeText = (parsed as JSONContent[]).map((n) => n.text ?? "").join("");
      } else if (record.plain_text) {
        codeText = record.plain_text;
      }
      return {
        type: "codeBlock",
        attrs: {
          blockId,
          language: props.language ? String(props.language) : "plaintext",
          wrapLines: Boolean(props.wrapLines),
          caption: props.caption ? String(props.caption) : "",
        },
        ...(codeText ? { content: [{ type: "text", text: codeText }] } : {}),
      };
    }

    case "math_block":
      return {
        type: "mathBlock",
        attrs: {
          blockId,
          latex: String(props.latex ?? record.plain_text ?? ""),
        },
      };

    case "mermaid_block":
      return {
        type: "mermaidBlock",
        attrs: {
          blockId,
          code: String(props.code ?? record.plain_text ?? "graph TD\n  A[Start] --> B[End]"),
          viewMode:
            props.viewMode === "code" || props.viewMode === "split" ? props.viewMode : "preview",
        },
      };

    case "table": {
      const contentData = safeParseJson<Partial<EnhancedTableData>>(record.content_json, {});
      const tableData: EnhancedTableData = {
        hasHeaderRow: Boolean(props.hasHeaderRow ?? contentData.hasHeaderRow ?? true),
        hasHeaderCol: Boolean(props.hasHeaderCol ?? contentData.hasHeaderCol ?? false),
        colWidths: Array.isArray(props.colWidths)
          ? (props.colWidths as number[])
          : Array.isArray(contentData.colWidths)
            ? contentData.colWidths
            : [],
        rows:
          Array.isArray(contentData.rows) && contentData.rows.length > 0
            ? contentData.rows
            : createEmptyTableData(3, 3).rows,
      };
      return tableDataToTiptapNode(tableData, blockId);
    }

    case "column_list": {
      const cols = children.filter((c) => c.record.block_type === "column");
      const colNodes =
        cols.length >= 2
          ? cols.map((c) => convertSingleBlock(c))
          : [
              {
                type: "column",
                attrs: { blockId: ulid(), widthRatio: 0.5 },
                content: [{ type: "paragraph", attrs: { blockId: ulid() } }],
              },
              {
                type: "column",
                attrs: { blockId: ulid(), widthRatio: 0.5 },
                content: [{ type: "paragraph", attrs: { blockId: ulid() } }],
              },
            ];
      return {
        type: "columnList",
        attrs: { blockId },
        content: colNodes,
      };
    }

    case "column": {
      const ratio = typeof props.widthRatio === "number" && props.widthRatio > 0 ? props.widthRatio : 0.5;
      return {
        type: "column",
        attrs: {
          blockId,
          widthRatio: ratio,
        },
        content: ensureNonEmptyContainer(convertSiblingsToTiptap(children)),
      };
    }

    case "image":
      return {
        type: "imageBlock",
        attrs: {
          blockId,
          attachmentId: props.attachmentId ?? null,
          src: String(props.src ?? ""),
          width: typeof props.width === "number" ? props.width : null,
          align: props.align === "left" || props.align === "right" ? props.align : "center",
          caption: String(props.caption ?? ""),
        },
      };

    case "audio":
      return {
        type: "audioBlock",
        attrs: {
          blockId,
          attachmentId: props.attachmentId ?? null,
          src: String(props.src ?? ""),
          title: String(props.title ?? ""),
          caption: String(props.caption ?? ""),
        },
      };

    case "video":
      if (isUploadedVideo(props)) {
        return { type: "fileBlock", attrs: { blockId, ...videoAttachment(props) } };
      }
      return {
        type: "videoBlock",
        attrs: {
          blockId,
          attachmentId: props.attachmentId ?? null,
          src: String(props.src ?? ""),
          title: String(props.title ?? ""),
          caption: String(props.caption ?? ""),
        },
      };

    case "pdf":
      return {
        type: "pdfBlock",
        attrs: {
          blockId,
          attachmentId: props.attachmentId ?? null,
          src: String(props.src ?? ""),
          title: String(props.title ?? "PDF 文档"),
          caption: String(props.caption ?? ""),
        },
      };

    case "file":
      return {
        type: "fileBlock",
        attrs: {
          blockId,
          attachmentId: props.attachmentId ?? null,
          src: String(props.src ?? ""),
          originalName: String(props.originalName ?? "未命名文件"),
          mimeType: String(props.mimeType ?? "application/octet-stream"),
          sizeBytes: typeof props.sizeBytes === "number" ? props.sizeBytes : 0,
          ...(props.caption ? { caption: String(props.caption) } : {}),
        },
      };

    case "bookmark":
      return {
        type: "bookmarkBlock",
        attrs: {
          blockId,
          url: String(props.url ?? ""),
          title: String(props.title ?? ""),
          description: String(props.description ?? ""),
          faviconBlobId: props.faviconBlobId ?? null,
          faviconUrl: props.faviconUrl ?? null,
        },
      };

    case "toc":
      return {
        type: "tocBlock",
        attrs: {
          blockId,
          maxLevel: typeof props.maxLevel === "number" ? props.maxLevel : 3,
        },
      };

    case "synced_block":
      return {
        type: "syncedBlock",
        attrs: {
          blockId,
          sourceBlockId: props.sourceBlockId ? String(props.sourceBlockId) : null,
        },
        content: ensureNonEmptyContainer(convertSiblingsToTiptap(children)),
      };

    case "subpage_ref":
      return {
        type: "subpageRef",
        attrs: {
          blockId,
          targetPageId: String(props.targetPageId ?? ""),
        },
      };

    case "database_ref":
      return {
        type: "databaseRef",
        attrs: {
          blockId,
          databaseId: String(props.databaseId ?? ""),
          viewId: props.viewId ? String(props.viewId) : null,
          title: props.title ? String(props.title) : null,
        },
      };

    default: {
      // Fallback unknown block types cleanly to paragraph preserving text
      const inline = parseInlineContent(record.content_json);
      return {
        type: "paragraph",
        attrs: { blockId },
        ...(inline
          ? { content: inline }
          : record.plain_text
            ? { content: [{ type: "text", text: record.plain_text }] }
            : {}),
      };
    }
  }
}

/**
 * Converts a flat array of `BlockRecord`s (with `parent_id` and Base62 `order_key`)
 * into a TipTap `doc` JSON structure.
 */
export function blocksToTiptapDoc(blocks: BlockRecord[]): JSONContent {
  const tree = buildBlockTree(blocks);
  if (tree.length === 0) {
    return {
      type: "doc",
      content: [{ type: "paragraph", attrs: { blockId: ulid() } }],
    };
  }
  return {
    type: "doc",
    content: convertSiblingsToTiptap(tree),
  };
}

// ---------------------------------------------------------------------------
// TipTap JSONContent -> BlockSnapshot[]
// ---------------------------------------------------------------------------

interface RawBlockItem {
  id: string;
  block_type: string;
  props: Record<string, unknown>;
  content: unknown;
  plain_text: string;
  children: RawBlockItem[];
}

function ensureId(attrs?: Record<string, unknown>): string {
  const existing = attrs?.blockId;
  if (typeof existing === "string" && existing.trim().length > 0) {
    return existing;
  }
  return ulid();
}

function collectRawBlocks(nodes: JSONContent[] | undefined): RawBlockItem[] {
  if (!nodes || nodes.length === 0) return [];
  const items: RawBlockItem[] = [];

  for (const node of nodes) {
    switch (node.type) {
      case "bulletList": {
        for (const li of node.content ?? []) {
          if (li.type === "listItem") {
            items.push(extractListItemRaw(li, "bullet_list_item"));
          }
        }
        break;
      }

      case "orderedList": {
        const start = typeof node.attrs?.start === "number" ? node.attrs.start : 1;
        const listItems = (node.content ?? []).filter((n) => n.type === "listItem");
        listItems.forEach((li, idx) => {
          items.push(
            extractListItemRaw(li, "ordered_list_item", idx === 0 && start !== 1 ? { start } : {}),
          );
        });
        break;
      }

      case "taskList": {
        for (const ti of node.content ?? []) {
          if (ti.type === "taskItem") {
            items.push(extractListItemRaw(ti, "todo_item", {
              checked: Boolean(ti.attrs?.checked), ...taskSchedule(ti.attrs ?? {}),
            }));
          }
        }
        break;
      }

      case "paragraph": {
        const inline = node.content ?? [];
        items.push({
          id: ensureId(node.attrs),
          block_type: "paragraph",
          props: {
            textColor: node.attrs?.textColor ?? null,
            bgColor: node.attrs?.bgColor ?? null,
            align: node.attrs?.textAlign ?? null,
          },
          content: inline,
          plain_text: extractPlainText(inline),
          children: [],
        });
        break;
      }

      case "heading": {
        const inline = node.content ?? [];
        const rawLevel = Number(node.attrs?.level ?? 1);
        const level = rawLevel >= 1 && rawLevel <= 3 ? rawLevel : 1;
        items.push({
          id: ensureId(node.attrs),
          block_type: "heading",
          props: {
            level,
            isToggleable: Boolean(node.attrs?.isToggleable),
            collapsed: Boolean(node.attrs?.collapsed),
            textColor: node.attrs?.textColor ?? null,
            bgColor: node.attrs?.bgColor ?? null,
            align: node.attrs?.textAlign ?? null,
          },
          content: inline,
          plain_text: extractPlainText(inline),
          children: [],
        });
        break;
      }

      case "toggleBlock": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "toggle",
          props: {
            summary: String(node.attrs?.summary ?? ""),
            collapsed: Boolean(node.attrs?.collapsed),
          },
          content: [],
          plain_text: extractPlainText(node),
          children: collectRawBlocks(node.content),
        });
        break;
      }

      case "blockquote": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "quote",
          props: {
            borderColor: node.attrs?.borderColor ?? null,
            textColor: node.attrs?.textColor ?? null,
            bgColor: node.attrs?.bgColor ?? null,
          },
          content: [],
          plain_text: extractPlainText(node),
          children: collectRawBlocks(node.content),
        });
        break;
      }

      case "callout": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "callout",
          props: {
            ...(node.attrs?.conflict ?? {}),
            icon: String(node.attrs?.icon ?? "💡"),
            bgColor: String(node.attrs?.bgColor ?? "blue"),
            borderColor: node.attrs?.borderColor ?? null,
          },
          content: [],
          plain_text: extractPlainText(node),
          children: collectRawBlocks(node.content),
        });
        break;
      }

      case "horizontalRule": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "divider",
          props: {},
          content: [],
          plain_text: "",
          children: [],
        });
        break;
      }

      case "codeBlock": {
        const inline = node.content ?? [];
        items.push({
          id: ensureId(node.attrs),
          block_type: "code_block",
          props: {
            language: String(node.attrs?.language ?? "plaintext"),
            wrapLines: Boolean(node.attrs?.wrapLines),
            caption: String(node.attrs?.caption ?? ""),
          },
          content: inline,
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      case "mathBlock": {
        const latex = String(node.attrs?.latex ?? "");
        items.push({
          id: ensureId(node.attrs),
          block_type: "math_block",
          props: { latex },
          content: [],
          plain_text: latex,
          children: [],
        });
        break;
      }

      case "mermaidBlock": {
        const code = String(node.attrs?.code ?? "");
        items.push({
          id: ensureId(node.attrs),
          block_type: "mermaid_block",
          props: {
            code,
            viewMode: String(node.attrs?.viewMode ?? "preview"),
          },
          content: [],
          plain_text: code,
          children: [],
        });
        break;
      }

      case "table": {
        const tableData = tiptapNodeToTableData(node);
        items.push({
          id: ensureId(node.attrs),
          block_type: "table",
          props: {
            hasHeaderRow: tableData.hasHeaderRow,
            hasHeaderCol: tableData.hasHeaderCol,
            colWidths: tableData.colWidths,
          },
          content: tableData,
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      case "columnList": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "column_list",
          props: {},
          content: [],
          plain_text: "",
          children: collectRawBlocks(node.content),
        });
        break;
      }

      case "column": {
        const widthRatio =
          typeof node.attrs?.widthRatio === "number" ? Number(node.attrs.widthRatio.toFixed(4)) : 0.5;
        items.push({
          id: ensureId(node.attrs),
          block_type: "column",
          props: { widthRatio },
          content: [],
          plain_text: "",
          children: collectRawBlocks(node.content),
        });
        break;
      }

      case "imageBlock": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "image",
          props: {
            attachmentId: node.attrs?.attachmentId ?? null,
            src: String(node.attrs?.src ?? ""),
            width: node.attrs?.width ?? null,
            align: String(node.attrs?.align ?? "center"),
            caption: String(node.attrs?.caption ?? ""),
          },
          content: [],
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      case "audioBlock": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "audio",
          props: {
            attachmentId: node.attrs?.attachmentId ?? null,
            src: String(node.attrs?.src ?? ""),
            title: String(node.attrs?.title ?? ""),
            caption: String(node.attrs?.caption ?? ""),
          },
          content: [],
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      case "videoBlock": {
        if (node.attrs && isUploadedVideo(node.attrs)) {
          const props = videoAttachment(node.attrs);
          items.push({
            id: ensureId(node.attrs),
            block_type: "file",
            props,
            content: [],
            plain_text: props.originalName,
            children: [],
          });
          break;
        }
        items.push({
          id: ensureId(node.attrs),
          block_type: "video",
          props: {
            attachmentId: node.attrs?.attachmentId ?? null,
            src: String(node.attrs?.src ?? ""),
            title: String(node.attrs?.title ?? ""),
            caption: String(node.attrs?.caption ?? ""),
          },
          content: [],
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      case "pdfBlock": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "pdf",
          props: {
            attachmentId: node.attrs?.attachmentId ?? null,
            src: String(node.attrs?.src ?? ""),
            title: String(node.attrs?.title ?? ""),
            caption: String(node.attrs?.caption ?? ""),
          },
          content: [],
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      case "fileBlock": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "file",
          props: {
            attachmentId: node.attrs?.attachmentId ?? null,
            src: String(node.attrs?.src ?? ""),
            originalName: String(node.attrs?.originalName ?? ""),
            mimeType: String(node.attrs?.mimeType ?? ""),
            sizeBytes: Number(node.attrs?.sizeBytes ?? 0),
            ...(node.attrs?.caption ? { caption: String(node.attrs.caption) } : {}),
          },
          content: [],
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      case "bookmarkBlock": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "bookmark",
          props: {
            url: String(node.attrs?.url ?? ""),
            title: String(node.attrs?.title ?? ""),
            description: String(node.attrs?.description ?? ""),
            faviconBlobId: node.attrs?.faviconBlobId ?? null,
            faviconUrl: node.attrs?.faviconUrl ?? null,
          },
          content: [],
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      case "tocBlock": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "toc",
          props: {
            maxLevel: Number(node.attrs?.maxLevel ?? 3),
          },
          content: [],
          plain_text: "",
          children: [],
        });
        break;
      }

      case "syncedBlock": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "synced_block",
          props: {
            sourceBlockId: node.attrs?.sourceBlockId ?? null,
          },
          content: [],
          plain_text: extractPlainText(node),
          children: collectRawBlocks(node.content),
        });
        break;
      }

      case "subpageRef": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "subpage_ref",
          props: {
            targetPageId: String(node.attrs?.targetPageId ?? ""),
          },
          content: [],
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      case "databaseRef": {
        items.push({
          id: ensureId(node.attrs),
          block_type: "database_ref",
          props: {
            databaseId: String(node.attrs?.databaseId ?? ""),
            viewId: node.attrs?.viewId ?? null,
            title: node.attrs?.title ?? null,
          },
          content: [],
          plain_text: extractPlainText(node),
          children: [],
        });
        break;
      }

      default:
        break;
    }
  }

  return items;
}

function extractListItemRaw(
  li: JSONContent,
  blockType: "bullet_list_item" | "ordered_list_item" | "todo_item",
  extraProps: Record<string, unknown> = {},
): RawBlockItem {
  const childrenNodes = li.content ?? [];
  const firstChild = childrenNodes[0];
  const isFirstPara = firstChild?.type === "paragraph";
  const inline = isFirstPara ? firstChild.content ?? [] : [];
  const restChildren = isFirstPara ? childrenNodes.slice(1) : childrenNodes;

  return {
    id: ensureId(li.attrs),
    block_type: blockType,
    props: {
      textColor: li.attrs?.textColor ?? null,
      bgColor: li.attrs?.bgColor ?? null,
      ...extraProps,
    },
    content: inline,
    plain_text: extractPlainText(inline),
    children: collectRawBlocks(restChildren),
  };
}

/**
 * Assigns stable Base62 fractional `order_key`s to a sibling list, preserving existing keys
 * whenever relative ordering has not changed so unchanged blocks emit zero spurious moves.
 */
function assignSiblingOrderKeys(
  siblings: RawBlockItem[],
  parentId: string | null,
  prevMap?: Map<string, BlockSnapshot>,
): string[] {
  const n = siblings.length;
  const assigned: (string | null)[] = new Array(n).fill(null);

  // First pass: keep existing keys for items that stayed in the same parent and are strictly increasing.
  // Use longest-increasing-subsequence style greedy preservation:
  const candidates: Array<{ idx: number; key: string }> = [];
  for (let i = 0; i < n; i++) {
    const prev = prevMap?.get(siblings[i].id);
    if (prev && prev.parent_id === parentId && prev.order_key) {
      candidates.push({ idx: i, key: prev.order_key });
    }
  }

  // Preserve a longest increasing subsequence in O(n log n). Keep the
  // earliest end of the best chain so swapping two neighbors stays stable.
  const tails: number[] = [];
  const parent: number[] = [];
  let bestEnd = -1;
  for (let i = 0; i < candidates.length; i++) {
    let low = 0;
    let high = tails.length;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (compareOrderKeys(candidates[tails[mid]].key, candidates[i].key) < 0) low = mid + 1;
      else high = mid;
    }
    if (low === tails.length) bestEnd = i;
    parent[i] = low > 0 ? tails[low - 1] : -1;
    tails[low] = i;
  }
  for (let i = bestEnd; i !== -1; i = parent[i]) {
    assigned[candidates[i].idx] = candidates[i].key;
  }
  // Second pass: fill any null slots between anchored keys
  let i = 0;
  while (i < n) {
    if (assigned[i] !== null) {
      i++;
      continue;
    }
    const start = i;
    while (i < n && assigned[i] === null) i++;
    const end = i; // exclusive

    let prevKey = start > 0 ? assigned[start - 1] : null;
    const nextKey = end < n ? assigned[end] : null;

    for (let k = start; k < end; k++) {
      const generated = generateOrderKeyBetween(prevKey, nextKey);
      assigned[k] = generated;
      prevKey = generated;
    }
  }

  return assigned as string[];
}

/**
 * Flattens a TipTap `doc` JSON into normalized `BlockSnapshot[]` ready for incremental diffing.
 */
export function tiptapDocToSnapshots(
  doc: JSONContent,
  prevSnapshots?: Map<string, BlockSnapshot>,
): BlockSnapshot[] {
  const rawTree = collectRawBlocks(doc.content);
  const flat: BlockSnapshot[] = [];

  const flatten = (siblings: RawBlockItem[], parentId: string | null) => {
    const keys = assignSiblingOrderKeys(siblings, parentId, prevSnapshots);
    for (let i = 0; i < siblings.length; i++) {
      const item = siblings[i];
      flat.push({
        id: item.id,
        parent_id: parentId,
        order_key: keys[i],
        block_type: item.block_type,
        props_json: stableStringify(item.props),
        content_json: JSON.stringify(item.content),
        plain_text: item.plain_text,
      });
      if (item.children.length > 0) {
        flatten(item.children, item.id);
      }
    }
  };

  flatten(rawTree, null);
  return flat;
}

/**
 * Normalizes backend `BlockRecord[]` into the same `BlockSnapshot` map shape used by the diff tracker.
 */
export function blockRecordsToSnapshotMap(blocks: BlockRecord[]): Map<string, BlockSnapshot> {
  const map = new Map<string, BlockSnapshot>();
  for (const b of blocks) {
    if (b.is_deleted) continue;
    const parsedProps = safeParseJson<Record<string, unknown>>(b.props_json, {});
    map.set(b.id, {
      id: b.id,
      parent_id: b.parent_id,
      order_key: b.order_key,
      block_type: b.block_type,
      props_json: stableStringify(parsedProps),
      content_json: b.content_json,
      plain_text: b.plain_text,
    });
  }
  return map;
}
