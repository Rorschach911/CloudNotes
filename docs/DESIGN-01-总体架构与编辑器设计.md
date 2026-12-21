# CloudNotes 详细设计 01 — 总体架构与块级编辑器设计

> **文档编号**：DESIGN-01  
> **版本**：v1.0  
> **对应 PRD**：`docs/PRD-云笔记系统需求文档与功能梳理.md` (v1.1)  
> **覆盖平台**：桌面端（Windows 10/11、macOS、Linux）+ 手机端（Android、iOS）

---

## 1. 架构设计原则与技术选型

### 1.1 四大核心设计原则
1. **单核全平台（Single Rust Core, Multi-Platform UI）**：将加解密、SQLCipher 存储、中文分词搜索、块级增量同步、PIN 锁状态机全部收敛在纯 Rust 核心库中，桌面端与手机端 100% 复用同一套底层实现，杜绝跨端加密格式漂移与逻辑不一致。
2. **默认全库加密（Encrypted by Default）**：所有工作空间默认以全库加密形态初始化，数据库、附件、缩略图、全文索引均不以明文落盘；内存中的解密密钥严格受生命周期与 PIN 锁状态管控。
3. **本地优先与无中心化锁定（Local-First & Serverless-Ready Sync）**：所有交互先写入本地加密 SQLCipher 数据库（毫秒级响应），再经由端到端加密增量同步至用户自己的 WebDAV / S3 / OSS / NAS，断网 100% 可用。
4. **聚焦核心体验，渐进扩展**：前期用高水准的**块级编辑器 + 增强型普通表格 + 双链 + 文件夹管理**形成强生产力闭环，底层 Block 模型为远期多维表格预留扩展点，避免初期过度设计。

### 1.2 核心技术栈选型与论证

| 层级 | 选定技术 | 选型依据 |
| :--- | :--- | :--- |
| **跨端容器** | **Tauri v2** | 原生同时支持 Windows/macOS/Linux + Android/iOS；安装包体积小（桌面 ~15MB、移动 ~20MB）；Rust 原生后端无缝承载密码学与 SQLCipher；支持自定义安全协议（`cn-blob://`）实现内存流式解密预览，无需明文临时文件。 |
| **共享核心引擎** | **Rust (Cargo Workspace)** | 内存安全、无 GC 停顿、`zeroize` 显式清零敏感密钥内存；一次编写编译至桌面原生二进制 + Android JNI + iOS 静态库。 |
| **本地加密存储** | **SQLite + SQLCipher (`rusqlite`)** | 每工作空间独立 `.db` 文件实现天然物理隔离；SQLCipher 自动加密表数据、WAL 日志与内置 FTS5 索引页，无需维护额外的明文索引目录。 |
| **全文检索** | **SQLCipher FTS5 + Rust 预分词 (`jieba-rs` + `pinyin`)** | 绕开自定义 SQLite Tokenizer 在 iOS/Android 交叉编译的痛点：在 Rust 写入层将中文正文预处理为“分词 + 全拼 + 拼音首字母”存入受加密保护的 FTS5 影子表，实现 `<50ms` 中文+拼音检索。 |
| **前端框架** | **React 19 + TypeScript + Vite + Tailwind CSS** | 生态成熟、组件封装高效；配合 CSS Variables 实现亮/暗/护眼主题及各工作空间专属强调色；一套前端代码结合响应式布局 + 平台能力桥接适配桌面与移动端。 |
| **状态管理** | **Zustand + TanStack Query** | Zustand 管理客户端易失 UI 状态（多标签页、分屏、弹窗、锁屏遮罩）；TanStack Query 管理对 Rust Core 的异步查询缓存与 Tauri 事件驱动的增量失效刷新。 |
| **块级编辑器** | **TipTap (ProseMirror 内核)** | 业界最稳定的富文本与块级文档框架；自带成熟的 Table 扩展（满足增强型普通表格）、IME 中文输入法兼容性极佳、可深度定制每个 Block 节点的唯一 `block_id` 与多栏排版，且在桌面 WebView2 / WKWebView / Android WebView 上表现一致。 |
| **富媒体与专业渲染** | **Shiki (代码高亮) / KaTeX (公式) / Mermaid.js (图表) / PDF.js (内嵌 PDF)** | 全部支持离线打包运行，PDF.js 直接消费内存解密字节流，杜绝本地明文缓存。 |

---

## 2. 系统分层架构图

```mermaid
flowchart TB
    subgraph UI["表现层 UI Layer (React + TypeScript + Tailwind)"]
        ShellDesktop["桌面端外壳\n多标签 / 左右分屏 / 多窗口 / 托盘速记"]
        ShellMobile["手机端外壳\n侧滑抽屉 / 底部导航 / 软键盘工具栏"]
        EditorUI["块级编辑器 (ProseMirror / TipTap)\n普通表格 / 多栏 / 双链 / Slash 菜单"]
        FolderUI["文件夹资源视图 & 内置安全预览器\n图片灯箱 / PDF.js / 音视频流"]
        LockUI["客户端 PIN 锁与隐私遮罩层\n生物识别 / 防暴破冷却 / 恢复密钥"]
    end

    subgraph Bridge["桥接层 Tauri v2 IPC & Custom Protocol"]
        IPC["Type-Safe Commands & Events\n(tauri-specta 自动生成 TS 类型)"]
        BlobProto["自定义安全流协议 cn-blob://\n按需分块解密直出内存流"]
        NativePlugin["原生能力插件\nKeychain / Biometric / PowerMonitor / Tray"]
    end

    subgraph Core["Rust 共享核心引擎 (crates/)"]
        SecMgr["cn-security\nPIN 状态机 / 密钥托管 / 闲置与锁屏监控"]
        Crypto["cn-crypto\nArgon2id / 信封加密 / AES-256-GCM / Zeroize"]
        Storage["cn-storage\nSQLCipher 管理器 / Block 仓库 / 分数索引"]
        Search["cn-search\njieba 中文分词 / 拼音索引 / FTS5 检索引擎"]
        Sync["cn-sync\nHLC 增量 OpLog / E2EE 打包 / 冲突副本"]
        Port["cn-port\nMarkdown / HTML / PDF / Notion ZIP 导入导出"]
    end

    subgraph Persist["持久化与外部存储"]
        LocalDisk["本地隔离目录\n每工作空间独立 vault.meta + vault.db + blobs/*.enc"]
        Cloud["个人云后端 (仅存密文)\nWebDAV / S3 / OSS / R2 / 自建服务端"]
    end

    UI --> IPC
    EditorUI --> BlobProto
    FolderUI --> BlobProto
    LockUI --> NativePlugin

    IPC --> SecMgr
    IPC --> Storage
    IPC --> Search
    IPC --> Sync
    IPC --> Port
    BlobProto --> Crypto
    BlobProto --> Storage

    SecMgr --> Crypto
    Storage --> Crypto
    Search --> Storage
    Sync --> Crypto
    Sync --> Storage
    Port --> Storage

    Storage --> LocalDisk
    Sync --> Cloud
```

---

## 3. Monorepo 工程目录规划

采用 **pnpm Workspace（前端）+ Cargo Workspace（Rust 后端）** 的统一仓库结构，保证模块边界清晰、独立可测：

```text
20261221-CloudNotes/
├── docs/                          # 需求与详细设计文档
├── apps/
│   └── cloudnotes/                # Tauri v2 主应用 (同时打包 Desktop & Android/iOS)
│       ├── src/                   # React 前端入口、桌面/移动双外壳布局
│       │   ├── layouts/
│       │   │   ├── desktop/       # 多标签栏、分屏容器、侧边栏、状态栏
│       │   │   └── mobile/        # 侧滑抽屉、底部 Tab、软键盘工具条
│       │   ├── features/          # workspace / page-tree / folder / search / lock / sync / settings
│       │   ├── stores/            # Zustand 状态 (tabs, splitView, lockState, activeWorkspace)
│       │   └── lib/ipc.ts         # tauri-specta 自动生成的强类型 IPC 客户端
│       └── src-tauri/             # Tauri v2 胶水层 (commands, protocol, tray, mobile entry)
│           ├── src/
│           ├── gen/android/       # Tauri Android 原生工程 (Biometric, FLAG_SECURE)
│           └── gen/apple/         # Tauri iOS 原生工程 (FaceID/TouchID, Privacy Blur)
├── packages/
│   ├── editor/                    # 独立块级编辑器包 (TipTap Extensions, Slash, Table, Link, Diff)
│   ├── ui/                        # 跨端基础设计系统组件库 (主题 Token、图标、弹窗、虚拟列表)
│   └── shared-types/              # 前后端共享领域模型定义与校验
└── crates/                        # 纯 Rust 核心引擎 (零 UI 依赖，可独立跑全量单元测试)
    ├── cn-crypto/                 # 密码学原语、信封加密、.cnblob 分块流式加解密、恢复助记词
    ├── cn-storage/                # SQLCipher 连接池、Schema 迁移、Block CRUD、分数索引、Blob 库
    ├── cn-search/                 # jieba 分词、拼音转换、FTS5 查询构建与高亮片段提取
    ├── cn-security/               # 客户端 PIN 锁状态机、防暴破限流、深度锁密钥生命周期管理
    ├── cn-sync/                   # SyncTransport (WebDAV/S3)、HLC 时钟、OpLog 打包与冲突管理
    └── cn-port/                   # Markdown / Notion ZIP / 加密备份包导入导出
```

---

## 4. 桌面端与手机端自适应交互架构

同一套 React 应用根据运行时平台标识（`desktop` vs `mobile`）与视口宽度动态装载外壳，保持**心智一致、交互各自原生顺手**。

### 4.1 桌面端布局模型（Windows / macOS / Linux）
- **顶部标题与标签栏（38px）**：无边框自绘标题栏（适配 Windows 窗口控制按钮与 macOS 红绿灯），集成**多标签页（Tabs）**、新建标签按钮、右侧快捷“立即锁定（🔒）”按钮与同步状态指示灯。
- **左侧主导航栏（240px~360px 可拖拽/折叠）**：
  - 顶部：工作空间切换器（显示当前空间图标、名称、强调色条与加密锁徽章）；
  - 快捷入口：搜索（`Ctrl+K`）、收集箱/今日日记、关系图谱（后期）；
  - 核心树区：收藏夹（Favorites）→ 私有页面与文件夹树（支持虚拟滚动与拖拽排序）→ 模板库 → 回收站；
  - 底部：存储/同步状态摘要与设置入口。
- **主内容区（支持单栏 / 左右双栏分屏）**：
  - 每个标签页内部维护独立路由（可打开文档页、文件夹资源页或双链图谱）；
  - 支持任意页面右键或快捷键“在右侧分屏打开”，两栏共享同一份 Block 变更事件总线——在左栏编辑被右栏引用的块，右栏实时联动更新。
- **右侧可折叠检查器（260px）**：
  - 三个 Tab 切换：**大纲目录（TOC）** / **反向链接（Backlinks）** / **页面信息与历史版本**。
- **多窗口与全局闪念**：
  - 支持将任意标签拖出为独立窗口，或将页面弹出为置顶浮窗（Always on Top）；
  - 系统托盘常驻 + 全局热键（如 `Ctrl+Shift+N`）呼出轻量独立 Quick Capture 窗口。

### 4.2 手机端布局模型（Android / iOS）
- **单焦点阅读与编辑视图**：全屏专注当前文档，顶部极简导航条（左侧汉堡按钮展开侧滑抽屉、中间面包屑、右侧菜单/分屏大纲/一键锁定）。
- **侧滑抽屉（Navigation Drawer）**：顶部大按钮切换工作空间，下方为大触控热区的页面树与文件夹列表；支持左滑页面项快速收藏/移动/删除。
- **底部主导航栏（主页态显示，进入编辑态自动收起）**：`文档树` | `搜索` | `+ 速记`（居中突出按钮，支持直接新建文字/拍照加密入库/录音） | `最近访问` | `设置/锁屏`。
- **软键盘悬浮编辑条（Keyboard Accessory Bar）**：
  - 紧贴系统软键盘上方，单手即可完成：`撤销/重做`、`缩进/反缩进`、`H1/H2/列表/待办`、`插表格`、`插图片/相机`、`[[ 双链`、`收起键盘`；
  - 避免手机端依赖桌面悬停（hover）才能看到块手柄的问题：移动端聚焦某块时在工具条提供“块操作（移动/转换/复制链接/删除）”与长按拖拽排序。
- **多栏自动降级**：桌面端排版的 2~5 栏布局在手机端窄屏下自动按从左到右顺序**堆叠为单列流式排版**，不破坏原多栏数据结构，回到桌面端依然完整保留多栏比例。

---

## 5. 块级编辑器核心设计（Block-Based Editor）

### 5.1 统一 Block 数据模型与 ProseMirror 映射策略
为了同时满足 **ProseMirror 的流畅输入/撤回/中文 IME 体验** 与 **Notion/Wolai 风格的块级引用、增量同步、单块拖拽**，采用**“持久化 Block 树 + 编辑器视图模型双向桥接”**设计：

1. **Block 唯一标识**：文档中每一个顶层及嵌套块节点都强制绑定不可变的 `blockId`（ULID / UUIDv7，按时间有序且全局唯一）。新建块时由自定义 TipTap `UniqueID` 插件自动签发；复制粘贴块时自动重签新 ID 避免碰撞。
2. **数据加载流**：打开页面 → 前端调用 `get_page_blocks(workspace_id, page_id)` → Rust 从加密 SQLCipher 取出该页所有未删除的 Block 行，按 `parent_id + order_key` 组装为树 → 转换器将 Block 树映射为 ProseMirror JSON Doc 载入编辑器。
3. **块级增量保存流（核心）**：
   - 编辑期间前端记录已变更的块集合（通过 ProseMirror `Transaction` 的 `steps` 精确追踪受影响的 `blockId`），无需全页深度比对；
   - 经 `300ms` 防抖（或在切换标签、失焦、触发 PIN 锁前**立即同步 flush**），生成最小化变更列表 `Vec<BlockMutation>`：`UpsertBlock` / `MoveBlock` / `DeleteBlock`；
   - 通过单次 IPC `apply_block_mutations(page_id, mutations)` 发往 Rust Core；
   - Rust 在**单个 SQLite 事务**内原子完成：更新 `blocks` 表 → 同步更新 `fts_blocks`（中文+拼音分词）→ 解析并更新 `block_links`（双向链接与反链关系）→ 写入 `sync_ops`（增量同步日志）→ 触发 `page:updated` 事件通知其他分屏/窗口实时刷新。

```mermaid
sequenceDiagram
    participant User as 用户编辑
    participant PM as ProseMirror / TipTap
    participant Diff as BlockMutation 追踪器
    participant Rust as Rust Core (cn-storage)
    participant DB as SQLCipher (vault.db)
    participant Sync as cn-sync 调度器

    User->>PM: 输入文字 / 拖拽块 / 编辑表格
    PM->>Diff: Transaction Steps (标记脏 blockId)
    Note over Diff: 300ms 防抖 (锁屏/切页立即 Flush)
    Diff->>Rust: IPC apply_block_mutations(pageId, mutations)
    Rust->>DB: BEGIN TRANSACTION
    Rust->>DB: UPSERT/DELETE blocks (含 order_key)
    Rust->>DB: 更新 fts_blocks (jieba + 拼音预分词)
    Rust->>DB: 重建该块出链 block_links ([[ / (()
    Rust->>DB: APPEND sync_ops (分配 HLC 时间戳)
    Rust->>DB: COMMIT
    Rust-->>PM: 返回最新 HLC & 保存确认
    Rust-->>Sync: 异步唤醒增量加密同步任务
```

### 5.2 Block 节点 Schema 清单（MVP & V1.0）
每个 Block 在底层统一表示为 `{ id, page_id, parent_id, order_key, block_type, props_json, content_json }`：

| `block_type` | 说明 | `props_json` 关键属性 | 子块支持 |
| :--- | :--- | :--- | :---: |
| `paragraph` | 普通段落文本 | `textColor`, `bgColor`, `align` | 支持缩进子块 |
| `heading` | 标题（H1/H2/H3） | `level (1..3)`, `isToggleable`, `collapsed` | 折叠标题支持子块 |
| `bullet_list_item` | 无序列表项 | `textColor`, `bgColor` | 支持无限嵌套 |
| `ordered_list_item` | 有序列表项 | `start` | 支持无限嵌套 |
| `todo_item` | 待办清单项 | `checked (bool)` | 支持子待办 |
| `toggle` | 折叠列表块 | `collapsed (bool)` | 折叠隐藏子块 |
| `quote` | 引用块 | `borderColor` | 支持嵌套块 |
| `callout` | 高亮提示框 | `icon`, `bgColor`, `borderColor` | 支持嵌套块 |
| `divider` | 分割线 | — | 无 |
| `code_block` | 代码块 | `language`, `wrapLines`, `caption` | 无（纯文本） |
| `math_block` | 块级 LaTeX 公式 | `latex` | 无 |
| `mermaid_block` | Mermaid 图表块 | `code`, `viewMode (preview/split/code)` | 无 |
| `table` | **增强型普通表格（重点保留）** | `hasHeaderRow`, `hasHeaderCol`, `colWidths[]` | 子节点为行/单元格结构 |
| `column_list` / `column` | 多栏容器与单栏 | `column` 存 `widthRatio` (合计 1.0) | `column` 内含任意块 |
| `image` / `audio` / `video` / `pdf` / `file` | 媒体与附件块 | `attachmentId`, `width`, `align`, `caption` | 无 |
| `bookmark` | 网页书签卡片 | `url`, `title`, `description`, `faviconBlobId` | 无 |
| `toc` | 页内自动目录块 | `maxLevel` | 无 |
| `synced_block` | 同步块 / 块嵌入容器 | `sourceBlockId`（为空表示源块，非空为引用块） | 同步渲染源块子树 |
| `subpage_ref` | 子页面入口卡片 | `targetPageId` | 无 |
| *(预留)* `database_ref` | 远期多维表格占位 | `databaseId`, `viewId` | V3+ 扩展 |

### 5.3 增强型普通表格块详细设计（替代前期多维表）
既然前期暂不做重型多维表格，普通表格块必须做到**比 Markdown 原生表格好用得多、接近 Notion Simple Table + 轻量表格体验**：
- **数据结构**：表格整体作为单个 `table` Block 存储（`content_json` 内结构化保存 `rows -> cells -> richText + cellProps`），避免把每个单元格拆成独立 Block 导致大表格产生数百条碎块记录，兼顾读写性能与跨设备同步粒度。
- **核心交互能力**：
  - 悬停行首/列首的 `+` 号快速插入行/列，拖动行首/列首手柄自由调整行序与列序；
  - 支持开启/关闭“表头行”、“表头列”高亮底色；
  - 支持单列/单元格内容对齐（左对齐/居中/右对齐）与单元格独立背景色标注；
  - 支持拖拽列边框调整列宽（自动记忆在 `colWidths`）；
  - 单元格内支持完整行内样式：加粗、斜体、删除线、行内代码、文字色、超链接、页面双链 `[[` 与行内公式；
  - 键盘导航：`Tab` / `Shift+Tab` 切换下一/上一单元格，末行按 `Tab` 自动新增一行；`Enter` 单元格内换行；
  - **剪贴板兼容**：直接从 Excel / WPS / 网页复制多行多列粘贴时自动转为表格块；导出 Markdown 时自动转为标准 GFM Table。
  - **移动端体验**：表格外层包裹独立横向滑动容器（`overflow-x: auto`）并在边缘显示滑动阴影提示，点击单元格弹出轻量行列增删条。

### 5.4 双链、块引用与同步块实现机制
- **行内节点（Inline Marks / Nodes）**：
  - `pageLink`（输入 `[[` 触发）：存储 `{ targetPageId }`，渲染时实时从本地页面索引读取最新标题与图标（改名全局自动更新，无死链标题）；若页面进入回收站则自动置灰划线提示。
  - `blockRef`（输入 `((` 触发）：存储 `{ targetPageId, targetBlockId }`，渲染为带图标的引用徽章，桌面端悬停展示源块预览浮窗，点击跳转到源页面并高亮闪烁定位至目标块。
- **块级同步（Synced Block / 块嵌入）**：
  - 源块与引用块通过 `sourceBlockId` 关联；在任意引用位置编辑时，Mutation 自动重定向写入源块 `sourceBlockId`，同时广播 `block:synced` 事件刷新页面内/分屏内所有镜像副本。
- **反向链接实时维护**：
  - 每次 `apply_block_mutations` 保存块时，Rust 后端解析该块 `content_json` 与 `props_json` 中的所有 `pageLink`、`blockRef`、`synced_block`，增量比对更新 `block_links(source_block_id, source_page_id, target_page_id, target_block_id, link_type)` 索引表。查询某页反链只需一次主键索引扫描（`< 2ms`）。

### 5.5 文件夹页面与安全媒体预览管道
- **文件夹页面（借鉴 FlowUs）**：
  - 页面表新增 `node_type: 'document' | 'folder'`；
  - `folder` 类型页面既可展示其下的子文档与关联附件列表（支持列表/网格双视图、按类型过滤 PDF/图片/Office/音视频、批量拖入文件加密上传），也可以在顶部保留一段简短的文件夹说明区。
- **零明文落盘的 `cn-blob://` 预览管道**：
  - 所有图片/音频/视频/PDF 在编辑器中统一使用自定义协议地址，例如：`cn-blob://localhost/<workspace_id>/<attachment_id>`；
  - Tauri Rust 层拦截 `cn-blob://` 请求，校验当前工作空间是否处于**已解锁态**且客户端**未处于 PIN 锁定态**；
  - 校验通过后，Rust 按 HTTP `Range` 请求头直接定位 `.cnblob` 的对应加密分块，在内存中流式解密并通过 `Response` 返回字节流（支持大视频拖动进度条、大 PDF 分页加载，**全程磁盘零明文临时文件**）。

---

## 6. 关键性能与可靠性保障设计

| 风险点 | 架构应对措施 |
| :--- | :--- |
| **超长文档卡顿** | 超过 500 块的文档启用分级渲染与折叠子树懒加载（收起的折叠块子内容按需挂载 DOM）；侧边栏页面树采用虚拟滚动列表（`@tanstack/react-virtual`）。 |
| **输入延迟与频繁落盘** | 编辑器本地状态 0ms 响应输入；落盘走 300ms 批量事务防抖；SQLCipher 启用 `PRAGMA journal_mode = WAL` + `synchronous = NORMAL`，写操作耗时稳定 `< 5ms`。 |
| **移动端内存受限** | 图片列表自动生成加密压缩缩略图（WebP，最大边 480px），编辑区滚动出视口的大图释放解码缓存；移动端自动限制内存缓存页数与并发解密流数量。 |
| **异常强杀/断电不丢字** | SQLite WAL 保障事务原子性；前端在 `visibilitychange`（手机切后台）、窗口失焦、触发锁屏时主动触发同步 Flush，将未落盘的最后几百毫秒编辑立即写入数据库。 |
