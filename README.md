<div align="center">

<img src="./apps/cloudnotes/src/assets/logo.png" alt="CloudNotes" width="96" />

# CloudNotes

**Local-First, Encrypted-by-Default Cross-Platform Personal Cloud Notes**

*Zero-knowledge SQLCipher vaults · Three-state PIN lock · TipTap block editor & Multi-View Databases · End-to-end encrypted WebDAV/S3 sync · Built-in local MCP Server for AI tools*

[![Tauri v2](https://img.shields.io/badge/Tauri-v2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app/)
[![Rust](https://img.shields.io/badge/Rust-Workspace-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![React 19](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)](https://react.dev/)
[![SQLCipher](https://img.shields.io/badge/Encryption-SQLCipher%20%2B%20AES--256--GCM-2E7D32)](#security-architecture)
[![MCP](https://img.shields.io/badge/MCP-Streamable%20HTTP-6366F1)](#local-mcp-server-for-ai-tools)

**[English](#english)** | **[简体中文](#简体中文)**

</div>

---

<a id="english"></a>

## 📖 English

### Overview

**CloudNotes** is a privacy-first, local-first personal knowledge management system built with **Tauri v2**, a shared **Rust** core, and an adaptive **React 19 + TipTap** desktop/mobile UI.

Every workspace is **encrypted by default from day one** (zero plaintext written to disk—not even for full-text search indexes or attachment previews). You retain 100% data sovereignty: sync across devices through your own **S3-compatible object storage (MinIO / Cloudflare R2 / OSS)** or **WebDAV (Synology NAS / Nextcloud / Alist)** with client-side end-to-end encryption, export individual pages to **Markdown / Word (`.docx`) / PDF**, and optionally expose your unlocked vault to local AI agents via the built-in **MCP Server**.

> **Design Principles**: Strictly personal-use focused—no subscriptions, no paywalls, no artificial quotas, and zero cloud vendor lock-in.

---

### ✨ Key Features

#### 🔐 Default Full-Vault Encryption & Client PIN Lock
- **Zero-Plaintext Storage**: SQLCipher (AES-256) encrypted databases (`WAL` + `secure_delete`) with built-in encrypted FTS5 search index (`jieba-rs` Chinese segmentation + Pinyin indexing).
- **Streaming Encrypted Attachments (`.cnblob`)**: 64 KiB chunked AES-256-GCM AEAD with header AAD tamper/truncation protection, O(1) HTTP Range random seeking, and in-memory `cn-blob://` custom protocol preview (images, PDF, audio, video—zero plaintext temp files).
- **Envelope Key Hierarchy & Offline Recovery**: Argon2id KDF, HKDF domain-separated subkeys (`DB_KEY`, `BLOB_MASTER_KEY`, `SYNC_KEY`, `NODE_WRAP_KEY`), 24-word BIP-39 offline recovery kit, and `zeroize` memory scrubbing.
- **Multi-Workspace Physical Isolation**: Independent directories and databases per workspace, supporting both shared master key and independent workspace passwords.
- **Three-State PIN Lock (`Unlocked` / `QuickLocked` / `DeepLocked`)**: Enforced at the Rust `SecurityGuard` IPC layer (locked state rejects all data IPC calls), stepped anti-brute-force lockout, OS native keyring integration, window title privacy mask, Windows anti-screen-capture (`WDA_EXCLUDEFROMCAPTURE`), idle/sleep/`Win+L` auto-lock, and encrypted blind quick capture while locked.

#### 📝 Block Editor, Enhanced Tables & Rich Emoji
- **TipTap / ProseMirror Block Architecture**: Unique ULID `block_id` tracking, 300ms incremental `BlockMutation` diffing, drag-and-drop block handle, block zoom-in, synced blocks, 2–5 column responsive layouts, KaTeX math, Mermaid diagrams, syntax-highlighted code blocks, toggles, and Wolai-style callouts.
- **Slash Menu (`/`) & `+` Block Insert Parity**: Both `/` (with Chinese & Pinyin initial matching, e.g. `/bg`, `/dwb`, `/dm`, `/gl`, `/bq`) and the left-gutter `+` button expose all 26+ block types, with click-outside auto-dismiss across all popups.
- **Enhanced Simple Tables**: Drag/reorder rows & columns, header row/column styling, cell alignment & background colors, Excel/CSV clipboard paste, and horizontal scroll on mobile.
- **Bidirectional Links & Chinese/Pinyin Search**: `[[` page links (auto-create on Enter), `((` live block reference previews, real-time `block_links` backlinks inspector, and global `Ctrl+K` command palette.
- **Searchable Emoji Picker Everywhere**: 200+ categorized emojis searchable by English, Chinese, and Pinyin with recent-emoji persistence—insert directly inside **page titles**, page/workspace icons, Callouts, or inline via `:keyword` / `/emoji`.

#### 🗂️ Multi-View Relational Databases (Encrypted)
- **Full-Page & Inline Modes**: Create standalone full-page databases from the sidebar/command palette or embed live inline databases inside any document via `/dwb` / `/database`.
- **5 Interactive Views**: **Table** (with column aggregations: count/non-empty/sum/avg/min/max), **Board** (Kanban with drag-and-drop status columns), **Calendar** (monthly grid with quick date creation), **Gallery**, and **List**.
- **13 Field Types & Row-is-Page**: Title, Text, Number, Select, Multi-Select, Checkbox, Date, URL, Email, Phone, Created Time, Updated Time, Auto ID; compound `AND`/`OR` filters & multi-field sorting. Every database row is backed by a real document page with a live editable Properties header.

#### 🤖 Built-In Local MCP Server (For AI Tools)
- Exposes your local encrypted vault over **MCP Streamable HTTP** (`POST http://127.0.0.1:38741/mcp`, protocol `2025-03-26`) for **Antigravity, Claude Code, Cursor, Codex**, and other MCP clients.
- **Strict Security**: Loopback-only (`127.0.0.1`), constant-time Bearer Token auth, read-only toggle, per-workspace allowlist, and mandatory `SecurityGuard` gating (returns JSON-RPC `-32001` whenever CloudNotes is locked).
- **12 Tools + 2 Resources**: `list_workspaces`, `search_notes`, `get_page_tree`, `read_page`, `get_backlinks`, `list_databases`, `query_database`, `create_page`, `append_blocks`, `quick_capture`, `create_database_row`, `update_database_row`.
- One-click JSON / Codex TOML / cURL config generator in **Settings → MCP Server**.

#### ☁️ Zero-Knowledge Cloud Sync, Export & Background Residency
- **Lock-Free Incremental Sync**: Per-device append-only `.cnpack` delta packs (Zstd + AES-256-GCM), deduplicated `.cnblob` upload, HLC conflict detection preserving non-destructive conflict copies.
- **Data Sovereignty & Single-Page Export**: Export any page or database to **Markdown (`.md`)**, native **Word (`.docx`)**, or print-ready **PDF (`.pdf`)**; full-workspace Markdown export, cold encrypted `.cnote-vault` backup, and Markdown / Notion ZIP import.
- **Background Residency**: Desktop close-to-tray background running (keeps local MCP Server, background auto-sync daemon, and global shortcuts `Ctrl+Shift+N` / `Ctrl+Shift+L` alive) with optional OS launch-at-startup.

---

### 🏗️ Architecture & Workspace Layout

```text
CloudNotes/
├── crates/
│   ├── cn-core/        # Shared domain models, AppError, HLC clock, Database & MCP DTOs
│   ├── cn-crypto/      # Argon2id, vault.meta envelope, HKDF, 24-word recovery, 64KiB .cnblob AEAD
│   ├── cn-security/    # Three-state PIN state machine, SecurityGuard, anti-brute-force, OS keyring & hooks
│   ├── cn-storage/     # SQLCipher vault DB, pages/folders/blocks/databases CRUD, Base62 fractional index
│   ├── cn-search/      # jieba-rs + Pinyin tokenizer & encrypted FTS5 search/highlight engine
│   ├── cn-sync/        # WebDAV & S3 transports, append-only .cnpack engine, HLC conflict resolution
│   ├── cn-port/        # Single-page MD/DOCX/PDF export, workspace MD export, .cnote-vault & Notion import
│   └── cn-mcp/         # Local loopback MCP Streamable HTTP server with Bearer auth & SecurityGuard
├── packages/
│   ├── shared-types/   # Shared TypeScript IPC & domain type definitions
│   ├── ui/             # Design tokens (Light / Warm Paper / Dark), Popover, Modal, EmojiPicker, UI primitives
│   └── editor/         # TipTap block editor, enhanced table, slash/link/emoji popups, block handle
├── apps/
│   └── cloudnotes/     # Tauri v2 host (src-tauri/) + adaptive Desktop/Mobile React frontend (src/)
│       └── src-tauri/mobile-bridges/  # Android (Kotlin) & iOS (Swift) native security bridge plugins
└── docs/               # Full PRD and DESIGN-01 ~ DESIGN-04 architecture specifications
```

---

### 🚀 Quick Start (Development & Build)

#### Prerequisites
- **Node.js** 20+ & **pnpm** 9+
- **Rust** toolchain (`rustc` / `cargo` stable)
- **Windows**: MSVC Build Tools 2022 + WebView2 (pre-installed on Windows 10/11) + Strawberry Perl (for vendored OpenSSL/SQLCipher compilation)
- **macOS**: Xcode Command Line Tools
- **Linux**: `webkit2gtk`, `libssl-dev`, `pkg-config`

#### Run Locally
```bash
# Install workspace dependencies
pnpm install

# Launch desktop app in dev mode (Vite + Tauri)
pnpm tauri:dev
```

#### Run Tests & Production Build
```bash
# Rust full workspace tests (44 tests across 9 crates, including zero-plaintext & MCP audits)
cargo test --workspace

# Frontend typecheck, Vitest unit tests, and production bundle
pnpm -r typecheck && pnpm -r test && pnpm -r build

# Build native desktop installer
pnpm tauri:build
```

> **Mobile Builds (Android / iOS)**: Adaptive mobile UI and native security bridges (`CloudNotesSecurityPlugin.kt` / `CloudNotesSecurityPlugin.swift`) are included in [`apps/cloudnotes/src-tauri/mobile-bridges/`](./apps/cloudnotes/src-tauri/mobile-bridges/README.md). Follow the guide there with Android SDK/NDK or macOS Xcode 15+ to package APK/IPA builds.

---

### Self-hosted Web app

Run the multi-user browser app in one Docker container. An administrator provisions accounts and can schedule encrypted backups. The server decrypts notes while unlocked and uses its own data volume. Use a trusted host and HTTPS. See the [Docker deployment guide](./docs/Docker.md) for GHCR login, configuration, backups and limitations.

### 🐳 Self-Hosting Sync Server (Optional)

Desktop sync needs **no custom backend or database server**. Because all encryption happens client-side, any **S3-compatible bucket (MinIO / R2 / OSS)** or **WebDAV server (Synology DSM / Nextcloud)** works out of the box—running comfortably on a 512 MB VPS or an 8 GB Synology DS918+ NAS (~120–250 MB RAM):

```yaml
# Minimal 1-container MinIO (S3) deployment for Docker / Synology Container Manager
services:
  minio:
    image: minio/minio:latest
    container_name: cloudnotes-minio
    restart: unless-stopped
    command: server /data --console-address ":9001"
    ports:
      - "9000:9000"
      - "9001:9001"
    environment:
      MINIO_ROOT_USER: cloudnotes_admin
      MINIO_ROOT_PASSWORD: replace_with_strong_password
    volumes:
      - ./minio_data:/data
    mem_limit: 512m
```

Create a bucket + Access Key in the MinIO console (`:9001`), then enter the endpoint and credentials under **Settings → Cloud Sync** in CloudNotes.

---

### 🤖 Local MCP Server Configuration

Enable **Settings → MCP Server** inside CloudNotes, copy your Bearer Token, and add it to **Antigravity / Cursor / Claude Code**:

```json
{
  "mcpServers": {
    "cloudnotes": {
      "url": "http://127.0.0.1:38741/mcp",
      "headers": {
        "Authorization": "Bearer cn_mcp_your_generated_token"
      }
    }
  }
}
```

---

<a id="简体中文"></a>

## 📖 简体中文

### 项目简介

**CloudNotes** 是一款**本地优先、默认全库加密**的全平台个人加密云笔记系统，基于 **Tauri v2 + Rust 共享核心 + React 19 / TipTap** 构建，同时适配桌面端（Windows / macOS / Linux）与移动端（Android / iOS）。

系统从首次初始化起即强制全库加密，正文、全文索引与附件预览均**零明文落盘**；数据主权 100% 归个人所有，可通过自建 **S3 / MinIO** 或 **WebDAV（如群晖 NAS）** 实现端到端加密增量同步，支持单篇导出 **Markdown / Word (`.docx`) / PDF**，并内置**本地安全 MCP Server**，让 AI 工具在解锁状态下直接检索与读写你的个人知识库。

> **范围原则**：纯粹面向个人知识管理——无付费订阅、无会员配额、无云厂商锁定。

---

### ✨ 核心能力一览

#### 🔐 默认全库加密与客户端 PIN 锁
- **SQLCipher 全库加密**：本地数据库采用 SQLCipher（AES-256）+ WAL + `secure_delete`，中文 `jieba-rs` + 拼音 FTS5 索引内置于加密库内，硬盘零明文。
- **`.cnblob` 流式分块加密附件**：64 KiB 分块 AES-256-GCM AEAD，防篡改防截断，支持 `O(1)` HTTP Range 随机定位；通过自定义内存协议 `cn-blob://` 实现图片、PDF、音视频安全预览，不产生明文临时文件。
- **信封密钥体系与离线恢复**：Argon2id 密钥派生、HKDF 域隔离子密钥、24 词 BIP-39 离线恢复密钥、`zeroize` 内存清零。
- **多工作空间物理隔离**：每个工作空间独立目录与加密库，支持共享主密码或独立密码保护。
- **三态 PIN 锁（`已解锁 / 快速锁定 / 深度锁定`）**：Rust `SecurityGuard` 后端强制门禁（锁屏后拒访所有数据 IPC）、防暴破阶梯冷却、系统钥匙串托管、窗口标题隐私遮罩、Windows 防截屏保护、闲置/`Win+L`/休眠自动锁屏，以及锁屏盲写速记。

#### 📝 块级编辑器、增强表格与全场景 Emoji
- **TipTap 块级编辑**：唯一 ULID `block_id` 追踪、300ms 增量 Diff 持久化、块拖拽排序与块聚焦（Zoom-in）、同步块、2~5 栏响应式分栏、代码块高亮、KaTeX 数学公式、Mermaid 图表、折叠块与 Wolai 风格高亮提示框。
- **`/` 快捷输入与 `+` 新增行全量同步**：编辑区输入 `/`（支持中文与拼音首字母，如 `/bg` 表格、`/dwb` 多维表、`/dm` 代码块、`/gl` 提示框、`/bq` 表情）与悬停左侧 **`+`** 按钮均支持全部 26+ 种块格式，且所有弹出菜单点击空白处自动关闭。
- **增强型普通表格**：行列增删与拖拽排序、表头高亮、单元格对齐与配色、直接粘贴 Excel/CSV、移动端横滑适配。
- **双向链接与中文拼音检索**：`[[` 页面双链（回车一键新建）、`((` 块引用实时预览、右侧反链检查器与 `Ctrl+K` 全局命令面板。
- **全场景可检索 Emoji**：内置 200+ 分类表情，支持中文/拼音/英文搜索及最近使用记忆——支持直接插入**页面标题**、图标、提示框，以及正文 `:关键词` / `/bq` 快速插入。

#### 🗂️ 加密多维表（Multi-View Database）
- **整页 + 文档内联双形态**：可在侧边栏/命令面板新建整页多维表，或在任意文档内通过 `/dwb` 嵌入实时可编辑的多维表。
- **五种视图**：**表格视图**（支持列底统计：计数/非空/为空/求和/均值/最小/最大）、**看板视图**（拖拽卡片自动变更状态）、**日历视图**（月视图快速按日新建）、**画廊视图**、**列表视图**。
- **13 种字段与行即页面**：标题、文本、数字、单选、多选、复选框、日期、链接、邮箱、电话、创建时间、更新时间、自动编号；支持 `AND/OR` 复合筛选与多字段排序。每一行均关联独立文档页，打开行页面自动展示顶部属性栏。

#### 🤖 内置本地安全 MCP Server（供 AI 工具调用）
- 提供标准 **MCP Streamable HTTP** 服务端（`POST http://127.0.0.1:38741/mcp`），可接入 **Antigravity、Claude Code、Cursor、Codex** 等 AI 工具。
- 仅绑定回环地址 `127.0.0.1`，支持常量时间 Bearer Token 鉴权、只读模式、工作空间白名单，且受 `SecurityGuard` 强制保护（锁屏立即返回 `-32001` 拒绝访问）。
- 暴露 12 个工具（工作空间列表、中文/拼音全文检索、页面树、读取页面、反链、查询/写入多维表、新建页面、追加块、闪念速记等）与 2 类 Resources，在 **设置 → MCP 服务** 一键复制接入配置。

#### ☁️ 云同步、多格式导出与后台持续运行
- **无锁增量云同步**：Per-Device 追加写 `.cnpack`（Zstd + AES-256-GCM）、附件去重秒传、HLC 并发冲突检测与无损冲突副本保留。
- **单篇导出与数据主权**：每篇文档与多维表均支持一键导出 **Markdown (`.md`)**、原生 **Word (`.docx`)** 与高清 **PDF (`.pdf`)**；支持全库 Markdown 导出、冷备加密 `.cnote-vault` 归档，以及 Markdown 文件夹 / Notion ZIP 导入。
- **系统后台持续运行**：默认开启关闭窗口最小化到系统托盘，后台持续保活本地 MCP Server、定时静默自动云同步与全局快捷键（`Ctrl+Shift+N` / `Ctrl+Shift+L`），支持 Windows 开机自启动（可在 **设置 → 外观与存储** 中自由开关）。

---

### 🚀 本地开发与构建

```bash
# 1. 安装依赖
pnpm install

# 2. 启动桌面端开发模式（Windows PowerShell 如受脚本策略限制可用 cmd /c "pnpm tauri:dev"）
pnpm tauri:dev

# 3. 运行全量测试与生产构建
cargo test --workspace
pnpm -r typecheck && pnpm -r test && pnpm -r build
pnpm tauri:build
```

> 移动端（Android / iOS）打包请参考 [`apps/cloudnotes/src-tauri/mobile-bridges/README.md`](./apps/cloudnotes/src-tauri/mobile-bridges/README.md)。

---

### Web 版单容器部署

使用单个镜像在可信服务器上运行多用户 Web 版。管理员创建账号，用户可自行改名，绑定 Authenticator 并管理登录设备。浏览器先登录，再用主密码解锁。Web 版有独立的数据卷，服务器在解锁期间能读取明文。跨设备使用请配置 HTTPS。

首次安装请阅读 [Docker 部署指南](./docs/Docker.md)。另见[自动备份与恢复](./docs/Backups.md)、[终端登录](./docs/Terminal.md)和[本机安全设置](./docs/LocalSecurity.md)。推送 main 后，GitHub Actions 构建 amd64 和 arm64 镜像。仅在确认 GHCR 的 `cloudnotes-web` 包已存在且为私有时才发布 `dev` 标签。

### 🐳 桌面客户端同步存储（群晖 NAS / 云服务器）

桌面客户端的同步存储**无需运行任何业务程序或数据库**（8G 内存的群晖 DS918+ 等 NAS 实测仅占用约 120~250 MB 内存）：
- **方式一（推荐）**：使用上方 `docker-compose.yml` 仅部署 **1 个 `minio/minio` 容器**（S3 协议），创建存储桶与 Access Key 后填入 **设置 → 云端同步**。
- **方式二（0 容器）**：直接在群晖套件中心开启官方 **WebDAV Server（HTTPS）**，在 CloudNotes 中选择 WebDAV 填入地址与账号密码即可。

---

### 📚 规格与设计文档

完整的产品需求与架构设计文档位于 [`docs/`](./docs/) 目录：
- [`PRD-云笔记系统需求文档与功能梳理.md`](./docs/PRD-云笔记系统需求文档与功能梳理.md)
- [`DESIGN-01-总体架构与编辑器设计.md`](./docs/DESIGN-01-总体架构与编辑器设计.md)
- [`DESIGN-02-数据模型与云同步协议设计.md`](./docs/DESIGN-02-数据模型与云同步协议设计.md)
- [`DESIGN-03-全库加密与客户端PIN锁安全设计.md`](./docs/DESIGN-03-全库加密与客户端PIN锁安全设计.md)
- [`DESIGN-04-接口契约与分期研发计划.md`](./docs/DESIGN-04-接口契约与分期研发计划.md)
