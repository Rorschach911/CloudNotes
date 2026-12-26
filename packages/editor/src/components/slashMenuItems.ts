import type { Editor } from "@tiptap/react";
import { ulid } from "ulid";
import { scoreChinesePinyinMatch } from "../utils/pinyin";
import { createEmptyTableData, tableDataToTiptapNode } from "../utils/tableClipboard";

export type SlashItemCategory = "基础块" | "强调与排版" | "专业与表格" | "媒体与高级块";

export interface SlashActionContext {
  onCreateInlineDatabase?: (title?: string) => Promise<{ databaseId: string; title: string } | null>;
  onOpenEmojiPicker?: () => void;
}

export interface SlashMenuItem {
  id: string;
  label: string;
  description: string;
  category: SlashItemCategory;
  icon: string;
  keywords: string[];
  action: (editor: Editor, ctx?: SlashActionContext) => void;
}

export const SLASH_MENU_ITEMS: SlashMenuItem[] = [
  {
    id: "paragraph",
    label: "正文段落",
    description: "普通文本段落",
    category: "基础块",
    icon: "¶",
    keywords: ["zw", "wb", "text", "paragraph", "p", "duanluo", "wenben"],
    action: (editor) => {
      editor.chain().focus().setParagraph().run();
    },
  },
  {
    id: "heading1",
    label: "一级标题",
    description: "大号章节标题 (H1)",
    category: "基础块",
    icon: "H1",
    keywords: ["h1", "bt1", "yjbt", "heading", "title", "biaoti"],
    action: (editor) => {
      editor.chain().focus().setHeading({ level: 1 }).run();
    },
  },
  {
    id: "heading2",
    label: "二级标题",
    description: "中号小节标题 (H2)",
    category: "基础块",
    icon: "H2",
    keywords: ["h2", "bt2", "ejbt", "heading", "subtitle", "biaoti"],
    action: (editor) => {
      editor.chain().focus().setHeading({ level: 2 }).run();
    },
  },
  {
    id: "heading3",
    label: "三级标题",
    description: "小号分段标题 (H3)",
    category: "基础块",
    icon: "H3",
    keywords: ["h3", "bt3", "sjbt", "heading", "biaoti"],
    action: (editor) => {
      editor.chain().focus().setHeading({ level: 3 }).run();
    },
  },
  {
    id: "bullet_list",
    label: "无序列表",
    description: "项目符号列表",
    category: "基础块",
    icon: "•",
    keywords: ["wxlb", "lb", "ul", "bullet", "list", "wuxuliebiao"],
    action: (editor) => {
      editor.chain().focus().toggleBulletList().run();
    },
  },
  {
    id: "ordered_list",
    label: "有序列表",
    description: "编号顺序列表",
    category: "基础块",
    icon: "1.",
    keywords: ["yxlb", "bh", "ol", "ordered", "number", "youxuliebiao"],
    action: (editor) => {
      editor.chain().focus().toggleOrderedList().run();
    },
  },
  {
    id: "todo_list",
    label: "待办清单",
    description: "可勾选任务复选框",
    category: "基础块",
    icon: "☑",
    keywords: ["db", "dbqd", "rw", "todo", "task", "checkbox", "daiban"],
    action: (editor) => {
      editor.chain().focus().toggleTaskList().run();
    },
  },
  {
    id: "toggle",
    label: "折叠块",
    description: "可展开/收起子内容并记住状态",
    category: "基础块",
    icon: "▸",
    keywords: ["zd", "zdk", "zdlb", "toggle", "collapse", "zhedie"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "toggleBlock",
          attrs: { blockId: ulid(), summary: "", collapsed: false },
          content: [{ type: "paragraph", attrs: { blockId: ulid() } }],
        })
        .run();
    },
  },
  {
    id: "callout",
    label: "高亮提示框",
    description: "带图标与 Wolai 护眼底色的提示框",
    category: "强调与排版",
    icon: "💡",
    keywords: ["gl", "glk", "ts", "tsk", "callout", "alert", "gaoliang", "tishikuang"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "callout",
          attrs: { blockId: ulid(), icon: "💡", bgColor: "blue" },
          content: [{ type: "paragraph", attrs: { blockId: ulid() } }],
        })
        .run();
    },
  },
  {
    id: "quote",
    label: "引用块",
    description: "突出引用一段文字或摘录",
    category: "强调与排版",
    icon: "❝",
    keywords: ["yy", "yyk", "quote", "blockquote", "yinyong"],
    action: (editor) => {
      editor.chain().focus().toggleBlockquote().run();
    },
  },
  {
    id: "divider",
    label: "分割线",
    description: "水平分隔线",
    category: "强调与排版",
    icon: "―",
    keywords: ["fg", "fgx", "hr", "divider", "line", "fengexian"],
    action: (editor) => {
      editor.chain().focus().setHorizontalRule().run();
    },
  },
  {
    id: "columns_2",
    label: "多栏布局",
    description: "2~5 栏自由拖拽宽度排版（移动端自动单列）",
    category: "强调与排版",
    icon: "▥",
    keywords: ["dl", "dlbj", "fl", "col", "columns", "layout", "duolan"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "columnList",
          attrs: { blockId: ulid() },
          content: [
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
          ],
        })
        .run();
    },
  },
  {
    id: "enhanced_table",
    label: "增强表格",
    description: "支持行列拖拽、表头高亮、单元格配色与粘贴 Excel",
    category: "专业与表格",
    icon: "⊞",
    keywords: ["bg", "zqbg", "table", "grid", "excel", "biaoge"],
    action: (editor) => {
      const tableNode = tableDataToTiptapNode(createEmptyTableData(3, 3));
      editor.chain().focus().insertContent(tableNode).run();
    },
  },
  {
    id: "inline_database",
    label: "多维表格",
    description: "支持表格/看板/日历/画廊/列表多视图、筛选排序与行即页面",
    category: "专业与表格",
    icon: "🗂️",
    keywords: ["dwb", "dwbg", "database", "db", "kanban", "board", "duoweibiao", "duoweibiaoge"],
    action: (editor, ctx) => {
      if (ctx?.onCreateInlineDatabase) {
        void ctx.onCreateInlineDatabase("内联多维表").then((created) => {
          if (!created) return;
          editor
            .chain()
            .focus()
            .insertContent({
              type: "databaseRef",
              attrs: {
                blockId: ulid(),
                databaseId: created.databaseId,
                viewId: null,
                title: created.title,
              },
            })
            .run();
        });
      } else {
        editor
          .chain()
          .focus()
          .insertContent({
            type: "databaseRef",
            attrs: { blockId: ulid(), databaseId: "", viewId: null, title: "内联多维表" },
          })
          .run();
      }
    },
  },
  {
    id: "emoji",
    label: "表情符号 (Emoji)",
    description: "打开表情选择器（或直接输入 :关键词 快速插入）",
    category: "基础块",
    icon: "😊",
    keywords: ["bq", "bqfh", "emoji", "smile", "face", "biaoqing", "biaoqingfuhao"],
    action: (editor, ctx) => {
      if (ctx?.onOpenEmojiPicker) {
        ctx.onOpenEmojiPicker();
      } else {
        editor.chain().focus().insertContent("😊 ").run();
      }
    },
  },
  {
    id: "code_block",
    label: "代码块",
    description: "语法高亮、语言切换、自动换行与一键复制",
    category: "专业与表格",
    icon: "</>",
    keywords: ["dm", "dmk", "code", "snippet", "daima"],
    action: (editor) => {
      editor.chain().focus().toggleCodeBlock().run();
    },
  },
  {
    id: "math_block",
    label: "数学公式",
    description: "块级 LaTeX 公式（KaTeX 离线渲染）",
    category: "专业与表格",
    icon: "∑",
    keywords: ["gs", "sxgs", "math", "latex", "katex", "formula", "gongshi"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "mathBlock",
          attrs: { blockId: ulid(), latex: "" },
        })
        .run();
    },
  },
  {
    id: "mermaid_block",
    label: "Mermaid 图表",
    description: "流程图、时序图、架构图（预览/分栏/源码）",
    category: "专业与表格",
    icon: "◈",
    keywords: ["mm", "tb", "lct", "mermaid", "diagram", "chart", "tubiao"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "mermaidBlock",
          attrs: {
            blockId: ulid(),
            code: "graph TD\n  A[需求梳理] --> B[设计落地]\n  B --> C[验证交付]",
            viewMode: "split",
          },
        })
        .run();
    },
  },
  {
    id: "image",
    label: "图片",
    description: "直接在正文中显示上传的图片",
    category: "媒体与高级块",
    icon: "🖼",
    keywords: ["tp", "img", "image", "photo", "tupian"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "imageBlock",
          attrs: { blockId: ulid(), src: "", align: "center", caption: "" },
        })
        .run();
    },
  },
  {
    id: "pdf",
    label: "PDF 阅读器",
    description: "嵌入式安全 PDF 预览块",
    category: "媒体与高级块",
    icon: "📄",
    keywords: ["pdf", "wd", "wendang"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "pdfBlock",
          attrs: { blockId: ulid(), src: "", title: "PDF 文档" },
        })
        .run();
    },
  },
  {
    id: "file",
    label: "文件附件",
    description: "图片、视频等文件以附件卡片保存",
    category: "媒体与高级块",
    icon: "📎",
    keywords: ["wj", "fj", "file", "attachment", "fujian", "图片附件", "上传视频"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "fileBlock",
          attrs: { blockId: ulid(), src: "", originalName: "未命名文件" },
        })
        .run();
    },
  },
  {
    id: "audio",
    label: "音频播放器",
    description: "内嵌加密音频播放",
    category: "媒体与高级块",
    icon: "🎵",
    keywords: ["yp", "audio", "music", "yinpin"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "audioBlock",
          attrs: { blockId: ulid(), src: "", title: "" },
        })
        .run();
    },
  },
  {
    id: "video",
    label: "视频链接",
    description: "嵌入视频直链、哔哩哔哩、YouTube 或 Vimeo",
    category: "媒体与高级块",
    icon: "🎬",
    keywords: ["sp", "video", "shipin", "bilibili", "youtube", "vimeo"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "videoBlock",
          attrs: { blockId: ulid(), src: "", title: "" },
        })
        .run();
    },
  },
  {
    id: "bookmark",
    label: "网页书签",
    description: "富媒体网页链接卡片",
    category: "媒体与高级块",
    icon: "🔖",
    keywords: ["sq", "wysq", "bookmark", "link", "url", "shuqian"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "bookmarkBlock",
          attrs: { blockId: ulid(), url: "", title: "" },
        })
        .run();
    },
  },
  {
    id: "toc",
    label: "页内目录 (TOC)",
    description: "自动提取 H1-H3 生成可跳转目录",
    category: "媒体与高级块",
    icon: "☰",
    keywords: ["ml", "dg", "toc", "outline", "mulu", "dagang"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "tocBlock",
          attrs: { blockId: ulid(), maxLevel: 3 },
        })
        .run();
    },
  },
  {
    id: "synced_block",
    label: "同步块",
    description: "一处编辑多处实时同步",
    category: "媒体与高级块",
    icon: "↻",
    keywords: ["tbk", "sync", "synced", "tongbukuai"],
    action: (editor) => {
      editor
        .chain()
        .focus()
        .insertContent({
          type: "syncedBlock",
          attrs: { blockId: ulid(), sourceBlockId: null },
          content: [{ type: "paragraph", attrs: { blockId: ulid() } }],
        })
        .run();
    },
  },
];

/**
 * Filters and ranks slash menu items by Chinese text, English aliases, and Pinyin initials
 * (e.g. `dm` -> 代码块, `bg` -> 增强表格, `gl` -> 高亮提示框).
 */
export function filterSlashMenuItems(
  query: string,
  items: readonly SlashMenuItem[] = SLASH_MENU_ITEMS,
): SlashMenuItem[] {
  const clean = query.replace(/^\/+/, "").trim();
  if (!clean) return [...items];

  const scored: Array<{ item: SlashMenuItem; score: number }> = [];
  for (const item of items) {
    const score = scoreChinesePinyinMatch(item.label, clean, [
      ...item.keywords,
      item.description,
    ]);
    if (score > 0) {
      scored.push({ item, score });
    }
  }

  scored.sort((a, b) => b.score - a.score);
  return scored.map((s) => s.item);
}
