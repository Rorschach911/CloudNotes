# CloudNotes 详细设计 04 — 前后端接口契约、交互基线与分期研发计划

> **文档编号**：DESIGN-04  
> **版本**：v1.0  
> **目标**：明确 Tauri v2 前后端 IPC 接口契约、统一错误码、跨端视觉与快捷键规范、分阶段交付里程碑与安全测试验收标准，使方案可直接进入编码落地。

---

## 1. Tauri v2 前后端接口契约（IPC Commands & Events）

采用 `tauri-specta` 从 Rust 函数签名自动导出 TypeScript 强类型定义（`apps/cloudnotes/src/lib/ipc.ts`），杜绝手写接口字段漂移。

### 1.1 统一门禁与错误模型（`AppError`）
除标记 `[Public]` 的锁屏/初始化接口外，其余全部命令均受 Rust `SecurityGuard` 强制拦截（锁定态直接返回 `ClientLocked`）：

```rust
#[derive(Serialize, specta::Type)]
#[serde(tag = "code", content = "detail")]
pub enum AppError {
    NotInitialized,                        // 首次启动未设置主密码与恢复密钥
    ClientLocked { mode: LockMode },       // 客户端已锁定（QuickLocked / DeepLocked）
    WorkspaceLocked { workspace_id: String }, // 独立高密空间未解锁
    InvalidCredentials { remaining_attempts: u8 },
    LockoutCooldown { retry_after_sec: u64 },
    PinDisabledRequireMaster,              // PIN 连续输错 10 次已禁用，需主密码/恢复密钥
    CryptoIntegrityFailed(String),         // GCM Tag 校验失败或文件损坏/被篡改
    NotFound(String),
    SyncTransportError(String),
    IoError(String),
}
```

### 1.2 核心 IPC 命令清单

| 领域 | Command 名称 | 权限级别 | 入参 / 出参核心说明 |
| :--- | :--- | :---: | :--- |
| **安全与 PIN 锁** | `get_security_status` | `[Public]` | 返回 `{ initialized, lock_state, pin_enabled, biometric_available, lockout_until, active_workspace_id }` |
| **安全与 PIN 锁** | `init_master_security` | `[Public]` | 入参 `{ master_password, pin_code?, enable_biometric }` → 生成恢复助记词并返回 `Vec<String>`（24 词，仅展示一次） |
| **安全与 PIN 锁** | `lock_client` | `[Public]` | 入参 `{ deep: bool }` → 立即切锁屏态、隐藏窗口标题、按策略清零内存密钥 |
| **安全与 PIN 锁** | `unlock_with_pin` | `[Public]` | 入参 `{ pin }` → 校验防暴破限流 → 解锁轻量锁或通过 OS 钥匙串解包 KEK 恢复空间 |
| **安全与 PIN 锁** | `unlock_with_password` | `[Public]` | 入参 `{ master_password }` → Argon2id 解包工作空间 DEK 并恢复全功能 |
| **安全与 PIN 锁** | `unlock_with_biometric` | `[Public]` | 唤起 Windows Hello / Touch ID / Face ID / Android BiometricPrompt 并解包 |
| **安全与 PIN 锁** | `unlock_with_recovery_kit` | `[Public]` | 入参 `{ mnemonic_words, new_master_password, new_pin? }` → 恢复密钥解包 DEK 并重设主密码与 PIN |
| **安全与 PIN 锁** | `update_security_policy` | `[Unlocked]` | 更新 PIN 码、自动锁定超时、锁屏清剪贴板、窗口防截屏开关、深度锁定宽限期 |
| **安全与 PIN 锁** | `rotate_master_password` | `[Unlocked]` | 校验旧主密码 → 信封重包裹各关联空间 DEK（`<500ms`，免重加密附件） |
| **工作空间** | `list_workspaces` | `[Unlocked]` | 返回空间列表（id、名称、图标、强调色、密钥模式、锁定状态、同步状态、磁盘占用） |
| **工作空间** | `create_workspace` | `[Unlocked]` | **默认全库加密**。入参 `{ name, icon, accent_color, custom_path?, independent_password? }` |
| **工作空间** | `switch_workspace` | `[Unlocked]` | 校验目标空间解锁状态，更新活跃空间并触发 `workspace:switched` |
| **工作空间** | `unlock_independent_workspace` | `[Unlocked]` | 解锁采用独立密码的高密级工作空间 |
| **工作空间** | `move_page_cross_workspace` | `[Unlocked]` | 跨空间迁移页面子树与关联 `.cnblob`（自动使用目标空间 `BLOB_MASTER_KEY` 重新流式加密） |
| **页面与文件夹** | `get_page_tree` | `[Unlocked]` | 返回当前空间全部未删除页面的轻量树节点（id, parent_id, order_key, node_type, title, icon, is_favorite, is_node_locked） |
| **页面与文件夹** | `create_page` | `[Unlocked]` | 入参 `{ parent_id?, after_page_id?, node_type: 'document'\|'folder', title, template_id? }` |
| **页面与文件夹** | `move_page` | `[Unlocked]` | 入参 `{ page_id, new_parent_id?, prev_order_key?, next_order_key? }` → 自动计算分数索引 |
| **页面与文件夹** | `update_page_meta` | `[Unlocked]` | 修改标题、图标、封面、宽屏/字体/只读锁、收藏状态、单页二次锁 |
| **页面与文件夹** | `trash_page` / `restore_page` / `purge_trash` | `[Unlocked]` | 软删除至回收站、恢复、彻底物理粉碎删除（同步回收孤立加密附件） |
| **页面与文件夹** | `get_folder_items` | `[Unlocked]` | 获取 FlowUs 风格文件夹下的子页面与直传加密附件列表（含缩略图 `cn-blob://` URI） |
| **块编辑与双链** | `get_page_blocks` | `[Unlocked]` | 返回指定页面完整有序 Block 树、页面元信息与当前 HLC 版本 |
| **块编辑与双链** | `apply_block_mutations` | `[Unlocked]` | **核心写入接口**：单事务批量处理 `UpsertBlock / MoveBlock / DeleteBlock`，同步维护 FTS5、双链与 `sync_ops` |
| **块编辑与双链** | `get_backlinks` | `[Unlocked]` | 查询指向某页面或某块的所有反向链接及上下文摘录 |
| **块编辑与双链** | `get_block_preview` | `[Unlocked]` | 根据 `target_block_id` 返回单块悬停预览内容（供 `((` 块引用悬浮卡片使用） |
| **块编辑与双链** | `list_page_snapshots` / `restore_page_snapshot` | `[Unlocked]` | 列出并恢复本地历史版本快照（Zstd 解压回写） |
| **加密附件** | `ingest_attachment_path` / `ingest_attachment_bytes` | `[Unlocked]` | 从本地路径/剪贴板字节流式加密落盘为 `.cnblob`（图片同步生成加密 WebP 缩略图），返回 `attachment_id` |
| **加密附件** | `open_attachment_external` | `[Unlocked]` | 前端确认风险后调用：临时解密至受控 `temp_external/` 并交由系统程序打开，注册关闭/锁屏自动覆写清理 |
| **搜索与速记** | `search_workspace` | `[Unlocked]` | 入参 `{ query, workspace_ids?, scope, tag_ids?, limit }` → 中文分词+拼音 FTS5 检索与高亮片段返回 |
| **搜索与速记** | `quick_capture_append` | `[Public/Unlocked]` | 全局闪念捕获追加至收集箱或今日日记（锁屏态下若启用盲投模式则写入待归档加密缓冲队列） |
| **云同步** | `configure_sync` / `test_sync_connection` | `[Unlocked]` | 配置 WebDAV / S3 (OSS/COS/R2/MinIO) 参数（凭证写入加密库/钥匙串）并测试连通性 |
| **云同步** | `trigger_sync` / `get_sync_status` | `[Unlocked]` | 触发/查询当前空间增量 Push & Pull 同步进度与冲突列表 |
| **导入与导出** | `export_markdown` / `export_vault_backup` | `[Unlocked]` | 导出标准 Markdown + 附件目录，或整库冷备份 `.cnote-vault` |
| **导入与导出** | `import_markdown_folder` / `import_notion_zip` | `[Unlocked]` | 解析外部文件夹或 Notion 导出包并自动加密导入当前工作空间 |

### 1.3 后端向前端推送事件（Tauri Events）
- `security:lock_changed`：Rust 监听到系统锁屏/休眠/闲置超时后主动推送，前端瞬间卸载敏感内存组件并渲染锁屏层；
- `page:blocks_synced`：某页面块被另一分屏、同步块编辑或云端 Pull 更新时触发，自动局部刷新所有打开该页的标签/分屏/窗口；
- `page:tree_changed`：侧边栏页面树增删改移后推送同步；
- `sync:progress`：实时推送同步状态（`idle` / `pushing` / `pulling` / `conflict_detected` / `error`）。

---

## 2. 跨端视觉规范与桌面快捷键基线

### 2.1 视觉与排版基线
- **主题体系**：内置 `纯净白（Light）`、`暖纸护眼（Warm Paper）`、`深邃暗夜（Dark）` 三套主题（支持跟随系统）；每个工作空间可在侧边栏顶部与标签图标呈现专属强调色，避免跨空间误操作。
- **中文阅读与写作排版优化**：
  - 默认无衬线字体栈：`"Inter", "PingFang SC", "Microsoft YaHei UI", "Noto Sans SC", sans-serif`；
  - 代码等宽字体栈：`"JetBrains Mono", "Cascadia Code", "Fira Code", monospace`；
  - 正文默认行高 `1.7`、字号 `15px`（桌面）/ `16px`（手机），标准正文最大宽度 `740px`（宽屏开关展开至 `100%`），内置柔和护眼的 Wolai 风格 10 色文本/背景高亮色板。

### 2.2 桌面端默认快捷键表（支持设置内全量自定义）

| 分类 | 快捷键 (Windows / Linux) | macOS | 功能说明 |
| :--- | :--- | :--- | :--- |
| **隐私安全** | `Ctrl + Shift + L` | `Cmd + Shift + L` | **全局/应用内一键立即锁定客户端（PIN 锁）** |
| **全局效率** | `Ctrl + Shift + N` | `Cmd + Shift + N` | 全局快捷键呼出闪念速记窗（Quick Capture） |
| **导航与检索** | `Ctrl + K` / `Ctrl + P` | `Cmd + K` / `Cmd + P` | 打开全局命令面板与中文+拼音极速检索 |
| **多工作空间** | `Ctrl + 1` ~ `Ctrl + 9` | `Cmd + 1` ~ `Cmd + 9` | 秒切第 1~9 个工作空间 |
| **标签与分屏** | `Ctrl + T` / `Ctrl + W` | `Cmd + T` / `Cmd + W` | 新建标签页 / 关闭当前标签页 |
| **标签与分屏** | `Ctrl + \` | `Cmd + \` | 切换右侧分屏对照模式 |
| **侧边栏** | `Ctrl + B` | `Cmd + B` | 折叠/展开左侧页面树导航栏 |
| **块级编辑** | `/` | `/` | 呼出块类型斜杠菜单（支持拼音首字母） |
| **块级编辑** | `[[` / `((` | `[[` / `((` | 插入页面双向链接 / 插入块级引用或嵌入 |
| **块级编辑** | `Alt + ↑ / ↓` | `Option + ↑ / ↓` | 上下快速移动当前块 |

---

## 3. 分期研发里程碑与验收计划（Roadmap）

按照**先稳固加密底座与多端骨架 → 再打磨块编辑器与普通表格 → 再打通云同步与双链搜索 → 最后做图谱导图进阶能力**的节奏推进：

```mermaid
flowchart LR
    M1["M1 安全底座与多端骨架\n全库加密 + PIN锁 + 多空间"]
    M2["M2 核心编辑与桌面体验\n块编辑器 + 普通表格 + 加密预览 + 多标签分屏"]
    M3["M3 知识网络与双端云同步\n双链 + 中文拼音搜索 + WebDAV/S3 E2EE同步"]
    M4["M4 可视化与深度打磨\n关系图谱 + 思维导图 + 导入导出 + 性能调优"]

    M1 --> M2 --> M3 --> M4
```

### 里程碑 M1：工程骨架 + 默认全库加密 + 客户端 PIN 锁 + 多工作空间
- **研发交付项**：
  1. 初始化 Monorepo（`pnpm` + `Cargo Workspace` + `Tauri v2`），跑通 Windows 桌面端与 Android/iOS 移动端构建链路；
  2. 实现 `cn-crypto`（Argon2id、信封加密 `vault.meta`、HKDF 子密钥、24 词恢复密钥、`.cnblob` 流式分块加解密与完整单元测试）；
  3. 实现 `cn-storage`（SQLCipher 初始化、核心 DDL 迁移、多工作空间物理隔离、页面树 CRUD、分数索引）；
  4. 实现 `cn-security`（三态 PIN 锁状态机、Rust 后端 `SecurityGuard` 强制门禁、防暴破冷却、Windows 闲置/Win+L/休眠监听与标题遮罩）；
  5. 实现首次启动向导（设置主密码 + 备份 24 词恢复密钥 + 设置 PIN 锁）、锁屏页、桌面与手机自适应外壳、多工作空间切换与页面树管理。
- **阶段验收标准**：
  - 新建 2 个加密工作空间并创建页面树后，对整个数据目录执行明文字符串扫描确认 **0 明文残留**；
  - 触发手动/超时/锁屏 PIN 锁定后，前端显示遮罩、Windows 任务栏标题隐藏、直接调用数据 IPC 返回 `ClientLocked`；
  - 修改主密码耗时 `< 500ms`，使用 24 词恢复密钥可成功找回数据并重置密码。

### 里程碑 M2：块级编辑器 + 增强型普通表格 + 零明文媒体预览 + 桌面多标签/分屏
- **研发交付项**：
  1. 开发 `packages/editor`（基于 TipTap/ProseMirror）：`block_id` 唯一标识、基础文本/标题/列表/待办/折叠块、`/` 斜杠菜单（含拼音）、Markdown 实时语法、块拖拽手柄、2~5 栏多栏布局（移动端自动堆叠单列）；
  2. 实现专业块与**增强型普通表格块**（代码块高亮、LaTeX、Mermaid、Callout；普通表格行列拖拽增删、表头开关、对齐、单元格底色、粘贴 Excel/CSV、移动端横向滚动）；
  3. 实现 `apply_block_mutations` 块级增量事务落盘与多标签/左右分屏实时联动；
  4. 实现 `cn-blob://` 内存流式解密协议，支持编辑器与 FlowUs 风格文件夹页面内无缝预览加密图片、PDF.js、音视频（零临时明文文件）；
  5. 实现移动端软键盘悬浮编辑条、回收站、页面历史版本快照与 Markdown 导出。
- **阶段验收标准**：
  - 在桌面端完成包含多栏、代码、公式、普通表格与 50MB 加密 PDF/视频的复杂文档编辑与流畅预览，系统临时目录无明文文件生成；
  - 同一文档在手机端打开自动适配单列流式阅读，普通表格可横向滑动与编辑。

### 里程碑 M3：双向链接 + 中文拼音全文检索 + 桌面/手机 E2EE 云同步
- **研发交付项**：
  1. 实现 `[[` 页面双链、`((` 块引用与悬停预览、同步块（Synced Block）、反向链接面板、右侧悬浮大纲 TOC；
  2. 实现 `cn-search`（`jieba-rs` + `pinyin` 写入 SQLCipher 内置 FTS5）与 `Ctrl+K` 命令面板；
  3. 实现 `cn-sync`（`WebDavTransport` + `S3Transport`、Per-Device Append-Only `.cnpack` 增量加密包、附件秒传去重、HLC 多端并发冲突检测与冲突高亮副本保留、手机端附件按需懒加载）；
  4. 补齐全平台原生安全特性：Windows Hello、Android `FLAG_SECURE` + `BiometricPrompt`、iOS 后台模糊遮罩 + Face ID / Touch ID、桌面系统托盘与全局闪念捕获（`Ctrl+Shift+N`）；
  5. 实现 Notion ZIP 与 Markdown 文件夹导入。
- **阶段验收标准**：
  - 桌面端与手机端同时连接同一 WebDAV / S3 存储桶，在两端分别断网修改同一文档的不同块与同一块，联网同步后：不同块无感自动合并，同块冲突自动保留冲突高亮副本且 **0 字符丢失**；
  - 检查 WebDAV / S3 云端存储目录，确认仅有加密 `vault.meta`、`.cnpack` 与 `.cnblob`，零明文文件名与正文。

### 里程碑 M4：进阶可视化、体验打磨与远期扩展
- **研发交付项**：
  1. 全局与局部知识关系图谱（Knowledge Graph）；
  2. 页面大纲与思维导图双向切换视图；
  3. 单页二次独立锁定、本地定时自动轮转加密快照（`.cnote-vault`）、自定义 CSS 与全量快捷键自定义；
  4. `5,000+` 块大文档虚拟滚动与移动端低内存压测优化；
  5. *(远期可选 V3+)* 在预留的 `database_ref` 块基础上按需扩展多维表格。

---

## 4. 安全与可靠性自动化测试基线

在编码落地阶段，将以下自动化测试纳入核心质量门禁：

1. **密码学完整性与防篡改测试（`cn-crypto`）**：
   - 验证 `.cnblob` 任意 1 字节被篡改、末尾块被截断、不同 `blob_id` 文件互换时，解密均返回 `CryptoIntegrityFailed`；
   - 验证大文件（>10MB）任意 HTTP Range 字节区间流式解密与原始明文逐字节 `SHA-256` 完全一致；
   - 验证主密码轮换、恢复密钥恢复后历史数据与所有附件完整可读。
2. **零明文泄露自动化审计测试（CI 必跑）**：
   - 自动化测试写入包含独特探针词（如 `SECRET_CANARY_982734`）的标题、正文、表格单元格、PDF 文件名与内容并触发全文搜索和图片预览；
   - 测试结束后递归扫描整个应用数据目录及系统临时目录的全部二进制文件，断言探针词出现次数**严格等于 `0`**。
3. **离线并发同步混沌测试（`cn-sync`）**：
   - 使用内存模拟 `MockTransport` 启动 2~3 个虚拟设备实例，随机并发执行页面移动、块编辑、删除、普通表格修改后同步，断言最终所有设备状态完全一致且无静默数据丢失。
