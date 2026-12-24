/**
 * Zero-dependency Chinese + Pinyin + Pinyin-initials matching utility.
 * Covers all editor block types, common UI/knowledge-base terms, and arbitrary Chinese pages.
 */

const CHAR_PINYIN_MAP: Record<string, string> = {
  // Block types & editor terms
  段: "duan", 落: "luo", 文: "wen", 本: "ben", 普: "pu", 通: "tong", 正: "zheng",
  标: "biao", 题: "ti", 一: "yi", 二: "er", 三: "san", 级: "ji", 大: "da", 中: "zhong", 小: "xiao",
  无: "wu", 序: "xu", 列: "lie", 表: "biao", 有: "you", 项: "xiang", 目: "mu", 录: "lu",
  待: "dai", 办: "ban", 清: "qing", 单: "dan", 任: "ren", 务: "wu", 勾: "gou", 选: "xuan",
  折: "zhe", 叠: "die", 块: "kuai", 收: "shou", 起: "qi", 展: "zhan", 开: "kai",
  引: "yin", 用: "yong", 高: "gao", 亮: "liang", 提: "ti", 示: "shi", 框: "kuang", 警: "jing", 告: "gao",
  分: "fen", 割: "ge", 线: "xian", 横: "heng",
  代: "dai", 码: "ma", 程: "cheng", 脚: "jiao",
  数: "shu", 学: "xue", 公: "gong", 式: "shi",
  图: "tu", 增: "zeng", 强: "qiang", 简: "jian", 易: "yi", 格: "ge",
  多: "duo", 栏: "lan", 排: "pai", 版: "ban", 布: "bu", 局: "ju", 两: "liang", 四: "si", 五: "wu",
  片: "pian", 照: "zhao", 音: "yin", 频: "pin", 视: "shi", 附: "fu", 件: "jian", 档: "dang",
  网: "wang", 页: "ye", 书: "shu", 签: "qian", 链: "lian", 接: "jie",
  同: "tong", 步: "bu", 嵌: "qian", 入: "ru", 子: "zi", 维: "wei", 据: "ju", 库: "ku",
  // Common note / workspace words
  笔: "bi", 记: "ji", 备: "bei", 忘: "wang", 日: "ri", 周: "zhou", 月: "yue", 报: "bao",
  计: "ji", 划: "hua", 总: "zong", 结: "jie", 会: "hui", 议: "yi", 纪: "ji", 要: "yao",
  知: "zhi", 识: "shi", 研: "yan", 发: "fa", 设: "she", 架: "jia", 构: "gou", 需: "xu", 求: "qiu",
  工: "gong", 作: "zuo", 空: "kong", 间: "jian", 个: "ge", 人: "ren", 生: "sheng", 活: "huo",
  读: "du", 影: "ying", 灵: "ling", 感: "gan", 集: "ji", 箱: "xiang", 密: "mi", 隐: "yin", 私: "si",
  安: "an", 全: "quan", 加: "jia", 锁: "suo", 测: "ce", 试: "shi", 问: "wen", 案: "an", 例: "li",
  流: "liu", 时: "shi", 思: "si", 导: "dao", 脑: "nao",
  欢: "huan", 迎: "ying", 使: "shi", 云: "yun", 端: "duan", 地: "di",
  产: "chan", 品: "pin", 技: "ji", 术: "shu", 管: "guan", 理: "li", 财: "cai", 账: "zhang",
  习: "xi", 复: "fu", 盘: "pan", 模: "mo", 板: "ban", 夹: "jia",
  上: "shang", 下: "xia", 左: "zuo", 右: "you", 前: "qian", 后: "hou", 新: "xin", 建: "jian",
  删: "shan", 除: "chu", 改: "gai", 查: "cha", 找: "zhao", 搜: "sou", 索: "suo",
  红: "hong", 橙: "cheng", 黄: "huang", 绿: "lv", 蓝: "lan", 紫: "zi", 粉: "fen", 灰: "hui", 棕: "zong", 青: "qing",
};

/**
 * Extracts full pinyin and initials for Chinese characters in `text`.
 */
export function toPinyinTokens(text: string): { full: string; initials: string } {
  let full = "";
  let initials = "";

  for (const ch of text) {
    const mapped = CHAR_PINYIN_MAP[ch];
    if (mapped) {
      full += mapped;
      initials += mapped[0];
    } else if (/[a-zA-Z0-9]/.test(ch)) {
      const lower = ch.toLowerCase();
      full += lower;
      initials += lower;
    }
  }

  return { full, initials };
}

/**
 * Checks whether `query` matches `target` via:
 * 1. Direct case-insensitive substring match (Chinese or English)
 * 2. Extra keywords / aliases (exact prefix or substring)
 * 3. Pinyin initials match (e.g. `dm` -> `代码块`, `bg` -> `增强表格`, `gl` -> `高亮提示框`)
 * 4. Full pinyin substring match (e.g. `daima` -> `代码块`)
 */
export function scoreChinesePinyinMatch(
  target: string,
  query: string,
  keywords: readonly string[] = [],
): number {
  const q = query.trim().toLowerCase();
  if (!q) return 100;

  const lowerTarget = target.toLowerCase();
  if (lowerTarget === q) return 1000;
  if (lowerTarget.startsWith(q)) return 900;
  if (lowerTarget.includes(q)) return 800;

  // Check explicit keyword / pinyin aliases
  for (const kw of keywords) {
    const lkw = kw.toLowerCase();
    if (lkw === q) return 950;
    if (lkw.startsWith(q)) return 850;
    if (lkw.includes(q)) return 700;
  }

  // Auto-derived pinyin & initials
  const { full, initials } = toPinyinTokens(target);
  if (initials && initials === q) return 880;
  if (initials && initials.startsWith(q)) return 820;
  if (initials && initials.includes(q)) return 740;
  if (full && full.startsWith(q)) return 760;
  if (full && full.includes(q)) return 680;

  // Subsequence match on initials (e.g. `zbg` -> `增强表格` -> `zqbg`)
  if (initials && q.length >= 2) {
    let qi = 0;
    for (let i = 0; i < initials.length && qi < q.length; i++) {
      if (initials[i] === q[qi]) qi++;
    }
    if (qi === q.length) return 600;
  }

  return 0;
}

export function matchChineseOrPinyin(
  target: string,
  query: string,
  keywords: readonly string[] = [],
): boolean {
  return scoreChinesePinyinMatch(target, query, keywords) > 0;
}
