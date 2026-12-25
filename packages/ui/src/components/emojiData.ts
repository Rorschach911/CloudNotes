export interface EmojiEntry {
  emoji: string;
  name: string;
  keywords: string[];
  category: EmojiCategoryId;
}

export type EmojiCategoryId =
  | "smileys"
  | "gestures"
  | "work"
  | "symbols"
  | "nature"
  | "food"
  | "tech"
  | "travel";

export interface EmojiCategoryMeta {
  id: EmojiCategoryId;
  label: string;
  icon: string;
}

export const EMOJI_CATEGORIES: EmojiCategoryMeta[] = [
  { id: "smileys", label: "表情", icon: "😀" },
  { id: "gestures", label: "手势", icon: "👍" },
  { id: "work", label: "办公", icon: "📝" },
  { id: "symbols", label: "符号", icon: "✨" },
  { id: "tech", label: "科技", icon: "🚀" },
  { id: "nature", label: "自然", icon: "🌿" },
  { id: "food", label: "生活", icon: "☕" },
  { id: "travel", label: "地点", icon: "🌍" },
];

export const EMOJI_CATALOG: EmojiEntry[] = [
  // Smileys
  { emoji: "😀", name: "开心大笑", keywords: ["smile", "grin", "happy", "xiao", "kaixin", "dx"], category: "smileys" },
  { emoji: "😄", name: "眯眼笑", keywords: ["laugh", "smile", "happy", "xiao", "myx"], category: "smileys" },
  { emoji: "😁", name: "露齿笑", keywords: ["grin", "happy", "lcx", "xiao"], category: "smileys" },
  { emoji: "😂", name: "笑哭", keywords: ["joy", "lol", "haha", "xiaoku", "xk"], category: "smileys" },
  { emoji: "🤣", name: "满地打滚笑", keywords: ["rofl", "lol", "xiao"], category: "smileys" },
  { emoji: "😊", name: "微笑", keywords: ["blush", "smile", "weixiao", "wx"], category: "smileys" },
  { emoji: "😉", name: "眨眼", keywords: ["wink", "zhayan", "zy"], category: "smileys" },
  { emoji: "😍", name: "花痴喜爱", keywords: ["heart_eyes", "love", "ai", "xihuan"], category: "smileys" },
  { emoji: "🥰", name: "满心欢喜", keywords: ["love", "hearts", "xihuan", "kaixin"], category: "smileys" },
  { emoji: "🤩", name: "星星眼崇拜", keywords: ["star_struck", "wow", "amazing", "xx"], category: "smileys" },
  { emoji: "😎", name: "酷墨镜", keywords: ["cool", "sunglasses", "ku", "mojing"], category: "smileys" },
  { emoji: "🤓", name: "学霸眼镜", keywords: ["nerd", "geek", "xueba", "yanjing"], category: "smileys" },
  { emoji: "🧐", name: "单片镜思考", keywords: ["monocle", "inspect", "shencha", "sikao"], category: "smileys" },
  { emoji: "🤔", name: "思考", keywords: ["thinking", "hmm", "sikao", "sk", "xiang"], category: "smileys" },
  { emoji: "🤨", name: "挑眉怀疑", keywords: ["raised_eyebrow", "suspect", "huaiyi"], category: "smileys" },
  { emoji: "😐", name: "面无表情", keywords: ["neutral", "wuyu"], category: "smileys" },
  { emoji: "😶", name: "沉默无言", keywords: ["no_mouth", "silent", "chenmo"], category: "smileys" },
  { emoji: "😏", name: "得意坏笑", keywords: ["smirk", "deyi"], category: "smileys" },
  { emoji: "😌", name: "松口气安心", keywords: ["relieved", "anxin", "fangsong"], category: "smileys" },
  { emoji: "😴", name: "睡觉困", keywords: ["sleep", "zzz", "shuijiao", "kun"], category: "smileys" },
  { emoji: "🤯", name: "脑洞爆炸", keywords: ["exploding_head", "mindblown", "baozha", "naodong"], category: "smileys" },
  { emoji: "🥳", name: "庆祝派对", keywords: ["party", "celebrate", "qingzhu", "paidui"], category: "smileys" },
  { emoji: "😅", name: "尴尬流汗笑", keywords: ["sweat_smile", "ganga", "han"], category: "smileys" },
  { emoji: "😭", name: "大哭", keywords: ["sob", "cry", "ku", "daku"], category: "smileys" },
  { emoji: "😤", name: "傲娇生气", keywords: ["triumph", "angry", "shengqi"], category: "smileys" },
  { emoji: "😡", name: "愤怒", keywords: ["rage", "angry", "fennu", "nu"], category: "smileys" },
  { emoji: "😱", name: "惊恐尖叫", keywords: ["scream", "shock", "jingkong", "xia"], category: "smileys" },
  { emoji: "🥺", name: "委屈恳求", keywords: ["pleading", "weiqu", "kelian"], category: "smileys" },
  { emoji: "🤗", name: "拥抱", keywords: ["hug", "yongbao", "bao"], category: "smileys" },
  { emoji: "🤫", name: "嘘保密", keywords: ["shush", "secret", "baomi", "xu"], category: "smileys" },
  { emoji: "🫡", name: "敬礼收到", keywords: ["salute", "jingli", "shoudao"], category: "smileys" },
  { emoji: "🫠", name: "融化社死", keywords: ["melting", "ronghua"], category: "smileys" },

  // Gestures & People
  { emoji: "👍", name: "点赞赞成", keywords: ["thumbsup", "ok", "good", "zan", "dianzan", "bang"], category: "gestures" },
  { emoji: "👎", name: "反对踩", keywords: ["thumbsdown", "no", "fandui", "cai"], category: "gestures" },
  { emoji: "👏", name: "鼓掌喝彩", keywords: ["clap", "guzhang", "gz"], category: "gestures" },
  { emoji: "🙌", name: "举手欢呼", keywords: ["raised_hands", "hooray", "huanhu"], category: "gestures" },
  { emoji: "🤝", name: "握手合作", keywords: ["handshake", "deal", "woshou", "hezuo"], category: "gestures" },
  { emoji: "🙏", name: "感谢拜托", keywords: ["pray", "thanks", "ganxie", "baituo", "xiexie"], category: "gestures" },
  { emoji: "💪", name: "加油力量", keywords: ["muscle", "strong", "jiayou", "liliang"], category: "gestures" },
  { emoji: "✌️", name: "胜利耶", keywords: ["victory", "peace", "shengli", "ye"], category: "gestures" },
  { emoji: "👌", name: "OK没问题", keywords: ["ok_hand", "ok", "haode"], category: "gestures" },
  { emoji: "✍️", name: "写作记录", keywords: ["writing", "write", "xiezuo", "jilu"], category: "gestures" },
  { emoji: "👀", name: "围观查看", keywords: ["eyes", "look", "see", "kan", "weiguan"], category: "gestures" },
  { emoji: "🧠", name: "大脑知识", keywords: ["brain", "mind", "danao", "zhishi", "sikao"], category: "gestures" },
  { emoji: "🫶", name: "比心", keywords: ["heart_hands", "bixin", "ai"], category: "gestures" },
  { emoji: "👋", name: "挥手打招呼", keywords: ["wave", "hello", "hi", "nihao", "huishou"], category: "gestures" },
  { emoji: "🫵", name: "指向你", keywords: ["point", "you", "ni"], category: "gestures" },
  { emoji: "👨‍💻", name: "程序员开发", keywords: ["developer", "coder", "kaifa", "chengxuyuan"], category: "gestures" },
  { emoji: "👩‍🎨", name: "设计师创意", keywords: ["artist", "designer", "sheji", "chuangyi"], category: "gestures" },
  { emoji: "🧑‍🏫", name: "老师讲师", keywords: ["teacher", "laoshi", "jiaoxue"], category: "gestures" },
  { emoji: "🧙", name: "魔法师专家", keywords: ["mage", "wizard", "mofa", "zhuanjia"], category: "gestures" },
  { emoji: "🤖", name: "机器人AI", keywords: ["robot", "ai", "mcp", "bot", "jiqiren"], category: "gestures" },

  // Work & Study
  { emoji: "📝", name: "笔记文档", keywords: ["memo", "note", "biji", "wendang", "wd"], category: "work" },
  { emoji: "📄", name: "空白文档", keywords: ["page", "doc", "yemian", "wendang"], category: "work" },
  { emoji: "📑", name: "书签文档", keywords: ["bookmark_tabs", "shuqian", "mulu"], category: "work" },
  { emoji: "📚", name: "书堆知识库", keywords: ["books", "library", "shuji", "zhishiku", "zsk"], category: "work" },
  { emoji: "📖", name: "阅读书籍", keywords: ["book", "read", "yuedu", "shu"], category: "work" },
  { emoji: "📓", name: "笔记本", keywords: ["notebook", "bijiben", "bjb"], category: "work" },
  { emoji: "🗂️", name: "多维表索引", keywords: ["card_index", "database", "duoweibiao", "dwb", "fenlei"], category: "work" },
  { emoji: "📁", name: "文件夹", keywords: ["folder", "wenjianjia", "wjj"], category: "work" },
  { emoji: "📂", name: "打开文件夹", keywords: ["open_folder", "wenjianjia"], category: "work" },
  { emoji: "📋", name: "剪贴板清单", keywords: ["clipboard", "list", "qingdan", "renwu"], category: "work" },
  { emoji: "📌", name: "图钉置顶", keywords: ["pushpin", "pin", "zhiding", "tuding"], category: "work" },
  { emoji: "📍", name: "定位标记", keywords: ["round_pushpin", "location", "biaoji"], category: "work" },
  { emoji: "📎", name: "回形针附件", keywords: ["paperclip", "attachment", "fujian", "fj"], category: "work" },
  { emoji: "📅", name: "日历计划", keywords: ["calendar", "date", "rili", "jihua", "riji"], category: "work" },
  { emoji: "🗓️", name: "日程排期", keywords: ["spiral_calendar", "schedule", "richeng", "paiqi"], category: "work" },
  { emoji: "⏰", name: "闹钟提醒", keywords: ["alarm", "clock", "tixing", "shijian"], category: "work" },
  { emoji: "⏳", name: "沙漏倒计时", keywords: ["hourglass", "wait", "shalou", "dengdai"], category: "work" },
  { emoji: "📊", name: "柱状图数据", keywords: ["bar_chart", "chart", "data", "shuju", "tubiao", "baobiao"], category: "work" },
  { emoji: "📈", name: "上升趋势增长", keywords: ["chart_up", "growth", "zengzhang", "qushi"], category: "work" },
  { emoji: "📉", name: "下降趋势", keywords: ["chart_down", "xiajiang"], category: "work" },
  { emoji: "💼", name: "公文包工作", keywords: ["briefcase", "work", "gongzuo", "gz"], category: "work" },
  { emoji: "📥", name: "收集箱收件箱", keywords: ["inbox", "shoujixiang", "sjx"], category: "work" },
  { emoji: "📤", name: "发件箱导出", keywords: ["outbox", "export", "daochu"], category: "work" },
  { emoji: "🗃️", name: "归档卡片盒", keywords: ["card_file_box", "archive", "guidang", "kapian"], category: "work" },
  { emoji: "🏷️", name: "标签", keywords: ["label", "tag", "biaoqian", "bq"], category: "work" },
  { emoji: "🔖", name: "书签收藏", keywords: ["bookmark", "shuqian", "shoucang"], category: "work" },
  { emoji: "✏️", name: "铅笔编辑", keywords: ["pencil", "edit", "bianji"], category: "work" },
  { emoji: "🔍", name: "放大镜搜索", keywords: ["search", "mag", "sousuo", "chazhao"], category: "work" },
  { emoji: "💡", name: "灯泡灵感想法", keywords: ["bulb", "idea", "tip", "linggan", "xiangfa", "tishi"], category: "work" },
  { emoji: "🎯", name: "靶心目标OKR", keywords: ["dart", "target", "goal", "okr", "mubiao", "mb"], category: "work" },
  { emoji: "🏆", name: "奖杯成就", keywords: ["trophy", "win", "jiangbei", "chengjiu"], category: "work" },
  { emoji: "🎓", name: "毕业帽学习", keywords: ["graduation", "study", "xuexi", "kecheng"], category: "work" },

  // Symbols & Status
  { emoji: "✨", name: "闪耀亮点AI", keywords: ["sparkles", "ai", "magic", "shanyao", "liangdian", "xin"], category: "symbols" },
  { emoji: "🔥", name: "火焰热门重要", keywords: ["fire", "hot", "huo", "huoyan", "remen", "zhongyao"], category: "symbols" },
  { emoji: "⭐", name: "星星收藏", keywords: ["star", "favorite", "xingxing", "shoucang"], category: "symbols" },
  { emoji: "🌟", name: "闪亮星星", keywords: ["glowing_star", "star", "xingxing"], category: "symbols" },
  { emoji: "💫", name: "流星灵感", keywords: ["dizzy", "liuxing"], category: "symbols" },
  { emoji: "⚡", name: "闪电快速效率", keywords: ["zap", "fast", "lightning", "shandian", "kuaisu", "xiaolv"], category: "symbols" },
  { emoji: "💥", name: "碰撞爆发", keywords: ["boom", "baofa"], category: "symbols" },
  { emoji: "❤️", name: "红心喜爱", keywords: ["heart", "love", "red", "xin", "hongxin", "ai"], category: "symbols" },
  { emoji: "🧡", name: "橙心", keywords: ["orange_heart", "xin"], category: "symbols" },
  { emoji: "💛", name: "黄心", keywords: ["yellow_heart", "xin"], category: "symbols" },
  { emoji: "💚", name: "绿心", keywords: ["green_heart", "xin"], category: "symbols" },
  { emoji: "💙", name: "蓝心", keywords: ["blue_heart", "xin"], category: "symbols" },
  { emoji: "💜", name: "紫心", keywords: ["purple_heart", "xin"], category: "symbols" },
  { emoji: "✅", name: "绿勾已完成", keywords: ["white_check_mark", "done", "check", "wancheng", "duigou", "ok"], category: "symbols" },
  { emoji: "☑️", name: "复选框勾选", keywords: ["ballot_box_with_check", "check", "gouxuan"], category: "symbols" },
  { emoji: "❌", name: "叉号取消错误", keywords: ["x", "cross", "error", "cuowu", "quxiao"], category: "symbols" },
  { emoji: "⚠️", name: "警告注意", keywords: ["warning", "alert", "jinggao", "zhuyi"], category: "symbols" },
  { emoji: "❗", name: "感叹号重要", keywords: ["exclamation", "important", "zhongyao", "gantanhao"], category: "symbols" },
  { emoji: "❓", name: "问号疑问", keywords: ["question", "wenhao", "yiwen"], category: "symbols" },
  { emoji: "🔴", name: "红点紧急", keywords: ["red_circle", "urgent", "hong", "jinji"], category: "symbols" },
  { emoji: "🟠", name: "橙点高优", keywords: ["orange_circle", "cheng"], category: "symbols" },
  { emoji: "🟡", name: "黄点待定", keywords: ["yellow_circle", "huang"], category: "symbols" },
  { emoji: "🟢", name: "绿点正常", keywords: ["green_circle", "lv", "zhengchang"], category: "symbols" },
  { emoji: "🔵", name: "蓝点信息", keywords: ["blue_circle", "lan"], category: "symbols" },
  { emoji: "🟣", name: "紫点", keywords: ["purple_circle", "zi"], category: "symbols" },
  { emoji: "🔒", name: "锁定加密", keywords: ["lock", "secure", "encrypt", "jiami", "suo", "anquan"], category: "symbols" },
  { emoji: "🔓", name: "解锁", keywords: ["unlock", "jiesuo"], category: "symbols" },
  { emoji: "🔑", name: "钥匙密钥", keywords: ["key", "secret", "miyao", "yaoshi"], category: "symbols" },
  { emoji: "🛡️", name: "盾牌安全防护", keywords: ["shield", "security", "anquan", "dunpai", "fanghu"], category: "symbols" },
  { emoji: "🔗", name: "链接双链", keywords: ["link", "lianjie", "shuanglian"], category: "symbols" },
  { emoji: "💬", name: "对话评论", keywords: ["speech_balloon", "comment", "chat", "pinglun", "duihua"], category: "symbols" },
  { emoji: "🔔", name: "铃铛通知", keywords: ["bell", "notify", "tongzhi", "lingdang"], category: "symbols" },
  { emoji: "🎉", name: "拉花庆祝发布", keywords: ["tada", "party", "release", "qingzhu", "fabu"], category: "symbols" },
  { emoji: "🚩", name: "红旗里程碑", keywords: ["flag", "milestone", "lichengbei", "hongqi"], category: "symbols" },
  { emoji: "💯", name: "满分完美", keywords: ["100", "perfect", "manfen", "wanmei"], category: "symbols" },

  // Tech & Dev
  { emoji: "🚀", name: "火箭发布上线", keywords: ["rocket", "launch", "ship", "huojian", "fabu", "shangxian", "hj"], category: "tech" },
  { emoji: "💻", name: "笔记本电脑代码", keywords: ["laptop", "computer", "code", "diannao", "daima"], category: "tech" },
  { emoji: "🖥️", name: "桌面显示器", keywords: ["desktop", "zhuomian", "xianshiqi"], category: "tech" },
  { emoji: "📱", name: "手机移动端", keywords: ["phone", "mobile", "shouji", "yidong"], category: "tech" },
  { emoji: "⚙️", name: "齿轮设置配置", keywords: ["gear", "settings", "config", "shezhi", "peizhi"], category: "tech" },
  { emoji: "🛠️", name: "工具箱研发", keywords: ["tools", "build", "gongju", "kaifa"], category: "tech" },
  { emoji: "🔧", name: "扳手修复", keywords: ["wrench", "fix", "xiufu"], category: "tech" },
  { emoji: "🐛", name: "虫子Bug缺陷", keywords: ["bug", "issue", "chongzi", "quexian"], category: "tech" },
  { emoji: "🧪", name: "试管测试实验", keywords: ["test_tube", "test", "experiment", "ceshi", "shiyan"], category: "tech" },
  { emoji: "🧬", name: "DNA架构核心", keywords: ["dna", "core", "jiagou", "hexin"], category: "tech" },
  { emoji: "📦", name: "包裹发版组件", keywords: ["package", "box", "baoguo", "zujian"], category: "tech" },
  { emoji: "☁️", name: "云端同步", keywords: ["cloud", "sync", "yun", "tongbu"], category: "tech" },
  { emoji: "🔌", name: "插头插件MCP", keywords: ["plug", "plugin", "mcp", "chajian", "jiekou"], category: "tech" },
  { emoji: "📡", name: "卫星天线信号", keywords: ["satellite", "api", "xinhao", "tongxin"], category: "tech" },
  { emoji: "💾", name: "软盘保存存储", keywords: ["floppy_disk", "save", "storage", "baocun", "cunchu"], category: "tech" },
  { emoji: "🗄️", name: "文件柜数据库", keywords: ["file_cabinet", "db", "database", "shujuku"], category: "tech" },
  { emoji: "🎨", name: "调色板设计UI", keywords: ["art", "palette", "design", "ui", "sheji"], category: "tech" },
  { emoji: "🧩", name: "拼图模块扩展", keywords: ["puzzle", "module", "mokuai", "kuozhan"], category: "tech" },

  // Nature & Animals
  { emoji: "🌿", name: "绿叶自然", keywords: ["herb", "leaf", "nature", "lvye", "ziran"], category: "nature" },
  { emoji: "🌱", name: "嫩芽成长", keywords: ["seedling", "grow", "chengzhang", "nenya"], category: "nature" },
  { emoji: "🌲", name: "常青树", keywords: ["evergreen_tree", "tree", "shu"], category: "nature" },
  { emoji: "🌸", name: "樱花", keywords: ["cherry_blossom", "flower", "yinghua", "hua"], category: "nature" },
  { emoji: "🌻", name: "向日葵阳光", keywords: ["sunflower", "xiangrikui"], category: "nature" },
  { emoji: "☀️", name: "太阳晴天", keywords: ["sun", "sunny", "taiyang", "qingtian"], category: "nature" },
  { emoji: "🌙", name: "月亮夜晚暗夜", keywords: ["moon", "night", "dark", "yueliang", "yewan"], category: "nature" },
  { emoji: "🌈", name: "彩虹", keywords: ["rainbow", "caihong"], category: "nature" },
  { emoji: "❄️", name: "雪花冷静", keywords: ["snowflake", "cold", "xuehua"], category: "nature" },
  { emoji: "🌊", name: "海浪", keywords: ["ocean", "wave", "hailang"], category: "nature" },
  { emoji: "🐱", name: "小猫", keywords: ["cat", "mao", "xiaomao"], category: "nature" },
  { emoji: "🐶", name: "小狗", keywords: ["dog", "gou", "xiaogou"], category: "nature" },
  { emoji: "🦊", name: "狐狸", keywords: ["fox", "huli"], category: "nature" },
  { emoji: "🐼", name: "熊猫", keywords: ["panda", "xiongmao"], category: "nature" },
  { emoji: "🦄", name: "独角兽", keywords: ["unicorn", "dujiaoshou"], category: "nature" },
  { emoji: "🦉", name: "猫头鹰智慧", keywords: ["owl", "maotouying", "zhihui"], category: "nature" },

  // Food & Lifestyle
  { emoji: "☕", name: "咖啡提神", keywords: ["coffee", "cafe", "kafei", "kf"], category: "food" },
  { emoji: "🍵", name: "绿茶休息", keywords: ["tea", "cha", "lvcha"], category: "food" },
  { emoji: "🧋", name: "奶茶", keywords: ["bubble_tea", "naicha"], category: "food" },
  { emoji: "🍎", name: "苹果健康", keywords: ["apple", "pingguo"], category: "food" },
  { emoji: "🍉", name: "西瓜吃瓜", keywords: ["watermelon", "xigua"], category: "food" },
  { emoji: "🍕", name: "披萨", keywords: ["pizza", "pisa"], category: "food" },
  { emoji: "🍜", name: "拉面美食", keywords: ["ramen", "noodles", "lamian", "meishi"], category: "food" },
  { emoji: "🍰", name: "蛋糕甜点", keywords: ["cake", "dangao"], category: "food" },
  { emoji: "🎵", name: "音符音乐", keywords: ["music", "yinyue", "yinfu"], category: "food" },
  { emoji: "🎬", name: "电影场记板", keywords: ["clapper", "movie", "video", "dianying", "shipin"], category: "food" },
  { emoji: "🎮", name: "游戏手柄", keywords: ["video_game", "game", "youxi"], category: "food" },
  { emoji: "📷", name: "相机摄影", keywords: ["camera", "photo", "xiangji", "sheying"], category: "food" },
  { emoji: "🏃", name: "跑步运动", keywords: ["running", "sport", "paobu", "yundong"], category: "food" },
  { emoji: "🧘", name: "冥想专注", keywords: ["meditation", "focus", "mingxiang", "zhuanzhu"], category: "food" },
  { emoji: "💰", name: "钱袋财务", keywords: ["moneybag", "finance", "caiwu", "qian"], category: "food" },
  { emoji: "🎁", name: "礼物福利", keywords: ["gift", "liwu"], category: "food" },

  // Travel & Places
  { emoji: "🌍", name: "地球全球", keywords: ["earth", "world", "global", "diqiu", "shijie"], category: "travel" },
  { emoji: "🏠", name: "家首页", keywords: ["house", "home", "jia", "shouye"], category: "travel" },
  { emoji: "🏢", name: "办公楼公司", keywords: ["office", "company", "gongsi", "bangong"], category: "travel" },
  { emoji: "✈️", name: "飞机旅行出差", keywords: ["airplane", "travel", "feiji", "lvxing", "chuchai"], category: "travel" },
  { emoji: "🚗", name: "汽车出行", keywords: ["car", "qiche", "chuxing"], category: "travel" },
  { emoji: "🧭", name: "指南针导航", keywords: ["compass", "guide", "zhinanzhen", "daohang"], category: "travel" },
  { emoji: "🗺️", name: "地图路线图", keywords: ["world_map", "roadmap", "ditu", "luxiantu"], category: "travel" },
  { emoji: "⛰️", name: "山峰攀登", keywords: ["mountain", "shanfeng"], category: "travel" },
  { emoji: "🏖️", name: "海滩度假", keywords: ["beach", "vacation", "dujia", "haitan"], category: "travel" },
  { emoji: "🏕️", name: "露营", keywords: ["camping", "luying"], category: "travel" },
];

const RECENT_EMOJIS_KEY = "cloudnotes.recent_emojis.v1";

export function getRecentEmojis(): string[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.localStorage.getItem(RECENT_EMOJIS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string").slice(0, 16) : [];
  } catch {
    return [];
  }
}

export function recordRecentEmoji(emoji: string): string[] {
  const existing = getRecentEmojis().filter((e) => e !== emoji);
  const next = [emoji, ...existing].slice(0, 16);
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(RECENT_EMOJIS_KEY, JSON.stringify(next));
    } catch {
      // Ignore storage quota errors
    }
  }
  return next;
}

export function searchEmojis(query: string, limit = 48): EmojiEntry[] {
  const q = query.trim().toLowerCase();
  if (!q) return EMOJI_CATALOG.slice(0, limit);

  const scored: Array<{ entry: EmojiEntry; score: number }> = [];
  for (const entry of EMOJI_CATALOG) {
    let score = 0;
    if (entry.emoji === q) {
      score = 100;
    } else if (entry.name.toLowerCase().includes(q)) {
      score = entry.name.toLowerCase().startsWith(q) ? 90 : 75;
    } else {
      for (const kw of entry.keywords) {
        const k = kw.toLowerCase();
        if (k === q) {
          score = Math.max(score, 95);
        } else if (k.startsWith(q)) {
          score = Math.max(score, 80);
        } else if (k.includes(q)) {
          score = Math.max(score, 60);
        }
      }
    }
    if (score > 0) {
      scored.push({ entry, score });
    }
  }

  scored.sort((a, b) => b.score - a.score);
  return scored.slice(0, limit).map((s) => s.entry);
}
