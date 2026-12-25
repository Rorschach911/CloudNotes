import { describe, expect, it } from "vitest";
import { filterSlashMenuItems } from "../components/slashMenuItems";
import { matchChineseOrPinyin } from "../utils/pinyin";

describe("Slash menu Chinese + Pinyin initial matching", () => {
  it("matches /dm -> 代码块 as top result", () => {
    const results = filterSlashMenuItems("/dm");
    expect(results.length).toBeGreaterThan(0);
    expect(results[0].id).toBe("code_block");
    expect(results[0].label).toBe("代码块");
  });

  it("matches /bg -> 增强表格 as top result", () => {
    const results = filterSlashMenuItems("/bg");
    expect(results.length).toBeGreaterThan(0);
    expect(results[0].id).toBe("enhanced_table");
    expect(results[0].label).toBe("增强表格");
  });

  it("matches /gl -> 高亮提示框 as top result", () => {
    const results = filterSlashMenuItems("/gl");
    expect(results.length).toBeGreaterThan(0);
    expect(results[0].id).toBe("callout");
    expect(results[0].label).toBe("高亮提示框");
  });

  it("matches /gs, /dl, /zd, /db to their expected block types", () => {
    expect(filterSlashMenuItems("/gs")[0].id).toBe("math_block");
    expect(filterSlashMenuItems("/dl")[0].id).toBe("columns_2");
    expect(filterSlashMenuItems("/zd")[0].id).toBe("toggle");
    expect(filterSlashMenuItems("/db")[0].id).toBe("todo_list");
  });

  it("matches Chinese substrings and English aliases", () => {
    expect(filterSlashMenuItems("表格")[0].id).toBe("enhanced_table");
    expect(filterSlashMenuItems("mermaid")[0].id).toBe("mermaid_block");
    expect(filterSlashMenuItems("提示框")[0].id).toBe("callout");
  });

  it("supports pinyin matching for arbitrary Chinese page titles in [[ link popup", () => {
    expect(matchChineseOrPinyin("研发架构设计文档", "yfjg")).toBe(true);
    expect(matchChineseOrPinyin("周报总结", "zbzj")).toBe(true);
    expect(matchChineseOrPinyin("个人笔记", "biji")).toBe(true);
    expect(matchChineseOrPinyin("个人笔记", "xyz")).toBe(false);
  });

  it("matches /dwb -> 多维表格 and /bq -> 表情符号", () => {
    expect(filterSlashMenuItems("/dwb")[0].id).toBe("inline_database");
    expect(filterSlashMenuItems("/database")[0].id).toBe("inline_database");
    expect(filterSlashMenuItems("/bq")[0].id).toBe("emoji");
    expect(filterSlashMenuItems("/emoji")[0].id).toBe("emoji");
  });
});
