import { describe, expect, it } from "vitest";
import {
  parseClipboardToTableData,
  parseHtmlTableToTableData,
  parseTsvToTableData,
  tableDataToTiptapNode,
  tiptapNodeToTableData,
} from "../utils/tableClipboard";
import { extractPlainText } from "../codec/blockCodec";

describe("Excel / WPS TSV & HTML clipboard -> Enhanced Table parser", () => {
  it("parses standard Excel/WPS TSV clipboard into EnhancedTableData", () => {
    const tsv = "模块\t负责人\t状态\r\n编辑器\t前端\t已完成\r\n全库加密\tRust\t进行中\r\n";
    const data = parseTsvToTableData(tsv);

    expect(data).not.toBeNull();
    expect(data!.hasHeaderRow).toBe(true);
    expect(data!.hasHeaderCol).toBe(false);
    expect(data!.colWidths).toEqual([160, 160, 160]);
    expect(data!.rows).toHaveLength(3);
    expect(data!.rows[0]).toHaveLength(3);

    const node = tableDataToTiptapNode(data!, "01HTBL00000000000000000001");
    expect(node.type).toBe("table");
    expect(node.content![0].content![0].type).toBe("tableHeader");
    expect(node.content![1].content![0].type).toBe("tableCell");
    expect(extractPlainText(node)).toBe("模块\t负责人\t状态\n编辑器\t前端\t已完成\n全库加密\tRust\t进行中");

    const back = tiptapNodeToTableData(node);
    expect(back.rows).toHaveLength(3);
    expect(back.colWidths).toEqual([160, 160, 160]);
  });

  it("handles RFC-4180 quoted Excel cells with embedded newlines, tabs, and escaped quotes", () => {
    const tsv = '项目\t说明\n"CloudNotes"\t"第一行\n第二行 ""带引号"""\n单行\t普通值';
    const data = parseTsvToTableData(tsv);

    expect(data).not.toBeNull();
    expect(data!.rows).toHaveLength(3);
    const cellNode = tableDataToTiptapNode(data!);
    const text = extractPlainText(cellNode);
    expect(text).toContain('CloudNotes\t第一行 第二行 "带引号"');
  });

  it("normalizes ragged TSV rows to the widest column count", () => {
    const tsv = "A\tB\tC\n1\t2\n3";
    const data = parseTsvToTableData(tsv);

    expect(data).not.toBeNull();
    expect(data!.rows[0]).toHaveLength(3);
    expect(data!.rows[1]).toHaveLength(3);
    expect(data!.rows[2]).toHaveLength(3);
  });

  it("parses HTML <table> clipboard preserving header row and alignment", () => {
    const html = `
      <table>
        <thead>
          <tr><th>名称</th><th align="center">优先级</th><th style="text-align: right">耗时</th></tr>
        </thead>
        <tbody>
          <tr><td>增强表格</td><td align="center">P0</td><td style="text-align: right">2d</td></tr>
        </tbody>
      </table>
    `;
    const data = parseHtmlTableToTableData(html);

    expect(data).not.toBeNull();
    expect(data!.hasHeaderRow).toBe(true);
    expect(data!.rows).toHaveLength(2);
    expect(data!.rows[0][1].align).toBe("center");
    expect(data!.rows[0][2].align).toBe("right");
    expect(data!.rows[1][1].align).toBe("center");
  });

  it("returns null for normal plain text without tab-delimited columns", () => {
    expect(parseClipboardToTableData({ text: "这是一段普通段落文本，没有表格结构。" })).toBeNull();
    expect(parseClipboardToTableData({ html: "<p>普通 HTML 段落</p>", text: "普通文本" })).toBeNull();
  });
});
