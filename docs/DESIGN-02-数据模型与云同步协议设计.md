# CloudNotes 详细设计 02 — 数据模型、全文检索与端到端加密同步协议

> **文档编号**：DESIGN-02  
> **版本**：v1.0  
> **覆盖范围**：本地隔离存储目录、SQLCipher 数据库 Schema、中文+拼音全文检索、分数索引排序、无中心化 E2EE 云同步协议与冲突保护

---

## 1. 本地持久化目录布局（物理隔离设计）

每个工作空间拥有完全独立的目录、加密数据库与加密附件池，既满足多空间彻底隔离，又方便单独备份、迁移或指向移动硬盘/NAS 路径。

```text
<AppDataDir>/CloudNotes/
├── app_config.json                  # 非敏感全局外观配置（主题、语言、窗口尺寸、上次活跃空间 ID）
├── security.meta                    # 客户端 PIN 锁元数据（Argon2id 哈希、防暴破计数、生物识别开关；不含任何笔记明文）
├── workspace_registry.json          # 已挂载工作空间清单（workspace_id、本地路径、是否启用独立同步）
├── temp_external/                   # 默认空目录；仅用户显式“外部程序打开加密附件”时临时使用，关闭/锁屏立即覆写清空
└── workspaces/
    └── <workspace_id>/              # 每个工作空间独立目录（桌面端可自定义指向任意磁盘目录）
        ├── vault.meta               # 全库加密头（KDF 参数、Salt、Wrapped_DEK、恢复密钥封装体、版本号）
        ├── vault.db                 # SQLCipher 全库加密主库（含所有页面、块、双链、历史快照、FTS5 索引）
        ├── vault.db-wal             # SQLCipher 加密 WAL 日志（与主库同等加密）
        ├── vault.db-shm             # SQLite 共享内存索引（不含正文数据）
        ├── blobs/                   # 加密附件与缩略图池（文件名全部随机 UUID/哈希，无原始扩展名）
        │   └── <2位前缀>/
        │       └── <blob_id>.cnblob # 分块 AEAD 加密二进制容器
        └── backups/                 # 可选：本地定时轮转加密快照（.cnote-vault）
```

> **隐私设计要点**：工作空间的真实名称、图标、云同步凭证（WebDAV 密码 / S3 SecretKey）均加密存放在 `vault.db` 内部或 OS 钥匙串中，磁盘目录名仅暴露无意义的 UUID/ULID，从文件系统层面杜绝元数据泄露。

---

## 2. SQLCipher 核心数据模型（DDL 规范）

所有业务表均位于各工作空间的加密 `vault.db` 内，主键统一采用 **ULID / UUIDv7**（全局唯一、按时间单调递增，天然适配多端离线创建无主键冲突）。

### 2.1 工作空间元数据与页面节点表

```sql
-- 1. 工作空间内部配置（加密存储：空间名、图标、强调色、同步配置、默认模板等）
CREATE TABLE workspace_kv (
    key         TEXT PRIMARY KEY,
    value_json  TEXT NOT NULL,
    updated_at  INTEGER NOT NULL,
    hlc         TEXT NOT NULL
);

-- 2. 页面与文件夹节点表（统一树状结构）
CREATE TABLE pages (
    id                  TEXT PRIMARY KEY,            -- ULID
    parent_id           TEXT,                        -- NULL 表示根级页面
    order_key           TEXT NOT NULL,               -- 分数索引排序键（Fractional Indexing）
    node_type           TEXT NOT NULL DEFAULT 'document', -- 'document' | 'folder'
    title               TEXT NOT NULL DEFAULT '',
    icon                TEXT,                        -- Emoji 或 blob_id
    cover_json          TEXT,                        -- 封面配置（纯色/渐变/blob_id/偏移位置）
    page_props_json     TEXT NOT NULL DEFAULT '{}',  -- fullWidth, fontFamily, smallText, readOnlyLock, showToc
    is_favorite         INTEGER NOT NULL DEFAULT 0,
    is_template         INTEGER NOT NULL DEFAULT 0,
    -- 可选的单页二次独立加密（在全库加密之上提供“保险箱中的保险箱”）
    is_node_locked      INTEGER NOT NULL DEFAULT 0,
    node_lock_meta_json TEXT,                        -- 单页二次锁元数据（独立 KDF Salt / 标题是否隐藏）
    is_deleted          INTEGER NOT NULL DEFAULT 0,  -- 软删除（进入回收站）
    deleted_at          INTEGER,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    hlc                 TEXT NOT NULL                -- 最后修改混合逻辑时钟
);

CREATE INDEX idx_pages_parent_order ON pages(parent_id, order_key) WHERE is_deleted = 0;
CREATE INDEX idx_pages_favorite     ON pages(is_favorite, updated_at) WHERE is_deleted = 0;
CREATE INDEX idx_pages_deleted      ON pages(deleted_at) WHERE is_deleted = 1;
```

### 2.2 统一块模型、双向链接与普通表格存储

```sql
-- 3. 块表（Everything is a Block，包含段落、标题、列表、多栏、增强普通表格、附件块、同步块等）
CREATE TABLE blocks (
    id           TEXT PRIMARY KEY,            -- ULID
    page_id      TEXT NOT NULL,               -- 所属页面 ID
    parent_id    TEXT,                        -- NULL 表示页面顶层块；非空表示嵌套子块/多栏列内块
    order_key    TEXT NOT NULL,               -- 同级块分数索引
    block_type   TEXT NOT NULL,               -- paragraph | heading | table | column_list | synced_block ...
    props_json   TEXT NOT NULL DEFAULT '{}',  -- 块属性（如表格列宽/表头开关、高亮色、折叠状态、附件 ID）
    content_json TEXT NOT NULL DEFAULT '[]',  -- ProseMirror 行内节点 JSON 或增强普通表格单元格结构
    plain_text   TEXT NOT NULL DEFAULT '',    -- 提取的纯文本（位于加密库内，供搜索摘要与快速导出）
    is_deleted   INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    hlc          TEXT NOT NULL,
    FOREIGN KEY (page_id) REFERENCES pages(id)
);

CREATE INDEX idx_blocks_page_tree ON blocks(page_id, parent_id, order_key) WHERE is_deleted = 0;
CREATE INDEX idx_blocks_updated   ON blocks(page_id, updated_at);

-- 4. 双向链接与块引用关系表（由写入事务实时维护）
CREATE TABLE block_links (
    id               TEXT PRIMARY KEY,
    source_page_id   TEXT NOT NULL,
    source_block_id  TEXT NOT NULL,
    target_page_id   TEXT NOT NULL,
    target_block_id  TEXT,                    -- NULL 表示 [[ 页面双链；非空表示 (( 块引用或同步块
    link_type        TEXT NOT NULL,           -- 'page_link' | 'block_ref' | 'synced_block'
    created_at       INTEGER NOT NULL
);

CREATE INDEX idx_links_target_page  ON block_links(target_page_id, link_type);
CREATE INDEX idx_links_target_block ON block_links(target_block_id) WHERE target_block_id IS NOT NULL;
CREATE INDEX idx_links_source_block ON block_links(source_block_id);
```

### 2.3 附件元数据、标签与本地历史版本

```sql
-- 5. 加密附件与文件夹文件表
CREATE TABLE attachments (
    id              TEXT PRIMARY KEY,          -- attachment_id (ULID)
    page_id         TEXT NOT NULL,             -- 归属页面或文件夹页面
    block_id        TEXT,                      -- 关联块 ID（文件夹直传文件可为空）
    blob_id         TEXT NOT NULL,             -- 对应 blobs/<prefix>/<blob_id>.cnblob（支持内容哈希去重）
    thumb_blob_id   TEXT,                      -- 可选：加密缩略图（图片/PDF 封面，供画廊和移动端秒开）
    original_name   TEXT NOT NULL,             -- 原始文件名（仅存于加密库）
    mime_type       TEXT NOT NULL,
    size_bytes      INTEGER NOT NULL,          -- 原始明文字节大小
    sha256_plain    TEXT NOT NULL,             -- 明文 SHA-256（去重与完整性核验）
    meta_json       TEXT NOT NULL DEFAULT '{}',-- 宽高、音视频时长、PDF 页数
    is_deleted      INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    hlc             TEXT NOT NULL
);

CREATE INDEX idx_attachments_page ON attachments(page_id) WHERE is_deleted = 0;
CREATE INDEX idx_attachments_blob ON attachments(blob_id);

-- 6. 标签体系
CREATE TABLE tags (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    color       TEXT NOT NULL DEFAULT 'gray',
    created_at  INTEGER NOT NULL,
    hlc         TEXT NOT NULL
);

CREATE TABLE page_tags (
    page_id     TEXT NOT NULL,
    tag_id      TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (page_id, tag_id)
);

-- 7. 页面本地历史版本快照（Zstd 压缩存储，仅本地保留或按需同步）
CREATE TABLE page_snapshots (
    id              TEXT PRIMARY KEY,
    page_id         TEXT NOT NULL,
    snapshot_reason TEXT NOT NULL,             -- 'auto' | 'manual' | 'conflict_backup'
    blocks_zstd     BLOB NOT NULL,             -- Zstd 压缩后的整页 Block 树 JSON
    block_count     INTEGER NOT NULL,
    created_at      INTEGER NOT NULL
);

CREATE INDEX idx_snapshots_page_time ON page_snapshots(page_id, created_at DESC);
```

### 2.4 加密全文检索表（SQLCipher FTS5）与同步日志表

```sql
-- 8. 内置加密全文搜索索引表（全表随 SQLCipher 加密，零明文索引文件）
CREATE VIRTUAL TABLE fts_index USING fts5(
    entity_id UNINDEXED,      -- page_id 或 block_id
    page_id   UNINDEXED,
    entity_type UNINDEXED,    -- 'page_title' | 'block' | 'attachment_name'
    tokens,                   -- Rust 预分词结果：jieba 词元 + 原始字符 + 全拼 + 拼音首字母
    tokenize = 'unicode61 remove_diacritics 2'
);

-- 9. 块级增量同步操作日志表（OpLog）
CREATE TABLE sync_ops (
    op_id         TEXT PRIMARY KEY,            -- ULID
    hlc           TEXT NOT NULL,               -- 格式: "<48位毫秒时间戳Hex>-<16位逻辑计数Hex>-<DeviceID短码>"
    device_id     TEXT NOT NULL,
    entity_type   TEXT NOT NULL,               -- 'page' | 'block' | 'attachment' | 'tag' | 'kv'
    entity_id     TEXT NOT NULL,
    op_type       TEXT NOT NULL,               -- 'upsert' | 'delete'
    base_hlc      TEXT,                        -- 修改前的旧 HLC，用于多端并发冲突精准识别
    payload_json  TEXT NOT NULL,               -- 变更后完整字段快照（删除时为最小墓碑）
    is_pushed     INTEGER NOT NULL DEFAULT 0,  -- 0=待打包上传，1=已上传云端
    created_at    INTEGER NOT NULL
);

CREATE INDEX idx_sync_ops_unpushed ON sync_ops(is_pushed, hlc) WHERE is_pushed = 0;
CREATE INDEX idx_sync_ops_entity   ON sync_ops(entity_type, entity_id, hlc);

-- 10. 多设备同步游标表（记录每个远端设备已拉取的最新 Delta 包）
CREATE TABLE sync_cursors (
    remote_device_id  TEXT PRIMARY KEY,
    last_pack_seq     INTEGER NOT NULL DEFAULT 0,
    last_pack_hlc     TEXT NOT NULL DEFAULT '',
    updated_at        INTEGER NOT NULL
);
```

---

## 3. 中文分词与拼音全文检索方案（`cn-search`）

### 3.1 为什么选择“Rust 预分词 + 加密 FTS5”
- 若使用外置搜索引擎（如 Tantivy/MeiliSearch），需额外实现自定义加密文件系统，增加移动端体积与内存占用；
- 若在 SQLite 内编译 C 语言自定义 Tokenizer，在 Android NDK / iOS 交叉编译下极易踩坑；
- 将**预分词逻辑放在纯 Rust 写入管线**，写入 SQLCipher 内置 `FTS5`，既获得原生全库加密保护，又 100% 跨平台一致。

### 3.2 索引构建与查询流程
1. **索引生成**：当页面标题、块正文或附件文件名变更时，Rust `cn-search` 提取 `plain_text` 并生成空格分隔的 `tokens` 字符串：
   - 使用 `jieba-rs` 进行搜索引擎模式中文分词（如 `云笔记加密` → `云 笔记 加密 云笔记`）；
   - 同时对标题与短词生成**全拼**与**拼音首字母**（如 `云笔记` → `yunbiji ybj`）；
   - 英文单词与数字原样保留并小写化。
2. **检索执行**：用户输入查询串（如 `bj jiami` 或 `加密`）→ 自动拆分前缀通配查询 `tokens MATCH 'bj* jiami*'` → 按 `bm25()` 权重排序（标题权重 3.0，正文 1.0，附件名 1.5）→ 返回命中块列表，并在 Rust 层针对原始 `plain_text` 计算命中偏移高亮返回给前端展示。
3. **安全隔离**：处于“单页二次锁定”且未解锁的节点，其 `fts_index` 记录在锁定时不纳入搜索结果（查询自动 `JOIN pages` 过滤 `is_node_locked = 1` 且不在内存解锁集合内的记录）。

---

## 4. 兄弟节点排序算法：分数索引（Fractional Indexing）

在页面树和块树中，若采用整数 `position = 0, 1, 2, ...`，拖拽一个块会触发整组兄弟节点的重写，在多端离线同步时极易造成排序大面积冲突。

- **方案**：采用基于 Base62 字符集（`0-9A-Za-z`）的字典序分数索引（如 `a0`、`a1`、`a0V`）：
  - 在 `a0` 与 `a1` 之间插入新块 → 生成 `a0V`，**仅修改 1 行记录、仅产生 1 条 `sync_op`**；
  - 针对两台离线设备恰好在同一缝隙同时插入块的极端场景，在生成中点键时附加 2 位基于 `device_id` 派生的抖动后缀（Jitter），确保两端生成的 `order_key` 严格不相等，合并后自然按确定顺序排列且互不覆盖；
  - 当某个父节点下最大键长超过 `32` 字符时，在空闲同步窗口内由单一设备执行一次局部重平衡（Rebalance）。

---

## 5. 无中心化端到端加密云同步协议（`cn-sync`）

本方案最大的特点是**无需强制维护专属云服务器**，直接运行在用户现有的 **WebDAV（坚果云/NAS/Alist）** 或 **S3 兼容存储（阿里云 OSS / 腾讯云 COS / Cloudflare R2 / MinIO）** 之上，且云端全程**零知识（只见密文）**。

### 5.1 传输层抽象（`SyncTransport` Trait）

```rust
#[async_trait]
pub trait SyncTransport: Send + Sync {
    async fn put_object(&self, path: &str, data: Bytes, if_none_match: bool) -> Result<(), SyncError>;
    async fn get_object(&self, path: &str) -> Result<Option<Bytes>, SyncError>;
    async fn get_object_range(&self, path: &str, start: u64, end: u64) -> Result<Bytes, SyncError>;
    async fn head_object(&self, path: &str) -> Result<Option<ObjectMeta>, SyncError>;
    async fn list_prefix(&self, prefix: &str) -> Result<Vec<ObjectEntry>, SyncError>;
    async fn delete_object(&self, path: &str) -> Result<(), SyncError>;
}
```
- **首期实现**：`WebDavTransport` + `S3Transport`；
- **远期扩展**：实现 `SelfHostedTransport`（复用完全一致的加密包格式，仅额外增加 WebSocket 推送通知，触发设备秒级拉取）。

### 5.2 云端密文目录结构（Per-Device Append-Only 无锁设计）

```text
<RemoteRoot>/cloudnotes/<workspace_id>/
├── vault.meta                                  # 空间加密元数据头（新设备加入时首个拉取文件）
├── devices/
│   ├── <device_id_A>/
│   │   └── deltas/
│   │       ├── 00000001_<hlc>.cnpack           # 设备 A 的增量加密操作包（仅设备 A 写入）
│   │       └── 00000002_<hlc>.cnpack
│   └── <device_id_B>/
│       └── deltas/
│           └── 00000001_<hlc>.cnpack           # 设备 B 的增量加密操作包（仅设备 B 写入）
├── snapshots/
│   └── snap_<hlc>_<device_id>.cnsnap           # 定期压缩快照（如每累计 500 个增量包自动生成，加速新设备初始化）
└── blobs/
    └── <2位前缀>/
        └── <blob_id>.cnblob                    # 与本地 100% 相同的加密附件容器（先查 head 去重再上传）
```

> **为什么按 `devices/<device_id>/` 分目录追加写入？**  
> WebDAV 与 S3 均不原生提供强一致分布式锁。每个设备**只向自己的目录顺序追加不可变 `.cnpack` 文件**，彻底消除多设备同时写同一文件导致的覆盖与数据损坏！

### 5.3 完整同步流程（Push & Pull 状态机）

```mermaid
sequenceDiagram
    participant Local as 本地加密库 (SQLCipher)
    participant Sync as cn-sync 同步引擎
    participant Cloud as 个人云存储 (WebDAV / S3)

    Note over Sync: 1. 推送阶段 (Push)
    Sync->>Local: 查询 is_pushed = 0 的 sync_ops 及关联未上传 blob
    Sync->>Cloud: HEAD blobs/<prefix>/<blob_id>.cnblob (存在则秒传跳过)
    Sync->>Cloud: PUT blobs/<prefix>/<blob_id>.cnblob (已本地加密，直接上传)
    Sync->>Sync: 对同实体连续操作合并去重 -> Zstd 压缩 -> AES-256-GCM 加密 (.cnpack)
    Sync->>Cloud: PUT devices/<self_id>/deltas/<next_seq>_<hlc>.cnpack
    Sync->>Local: 事务标记这批 sync_ops.is_pushed = 1

    Note over Sync: 2. 拉取阶段 (Pull)
    Sync->>Cloud: LIST devices/ 获取所有其他设备增量包清单
    Sync->>Sync: 比对本地 sync_cursors，筛选 seq > last_pack_seq 的新包
    loop 按顺序拉取每个远端新包
        Sync->>Cloud: GET devices/<peer_id>/deltas/<seq>_<hlc>.cnpack
        Sync->>Sync: 使用 SYNC_KEY 验证 AEAD Tag 并解密解压
        Sync->>Local: 按 HLC 顺序应用变更 + 并发冲突检测 + 更新 FTS5/双链 + 推进 cursor
    end
    Sync-->>Local: 发出 sync:completed 事件刷新 UI
```

### 5.4 多设备离线并发冲突处理机制（零丢字承诺）
单人多设备场景下（例如手机地铁离线编辑了一段文字，回家又在电脑离线编辑了同一页），遵循**确定性收敛 + 绝不静默丢数据**原则：

1. **场景 A：两端编辑了不同页面，或同一页面的不同块**
   - 各自的 `block_id` 不同，顺序由带抖动的 `order_key` 决定；
   - **100% 自动无冲突合并**，用户完全无感。
2. **场景 B：两端离线同时修改了同一个 `block_id` 的内容**
   - **冲突检测**：拉取远端 `op` 时，发现本地该块的当前 `local_hlc` 不等于远端修改所基于的 `op.base_hlc`，且 `local.device_id != op.device_id`，且新旧正文确实不同；
   - **确定性胜出**：按 HLC 字典序（物理毫秒时间戳 + 逻辑计数 + 设备 ID）较大者作为主块内容，确保桌面端和手机端最终自动收敛到一致状态；
   - **冲突零丢失留存**：系统自动将落败一方的完整内容：
     1. 立即存入 `page_snapshots`（标记 `snapshot_reason = 'conflict_backup'`）；
     2. 在冲突块紧邻下方自动插入一个带警示样式的**冲突保留高亮块**（`callout`，标注来源设备与时间，如 `⚠️ 冲突副本（来自 Android 手机 · 12-21 10:15）`），方便用户一眼对比并手动保留/删除。
3. **场景 C：一端修改了块，另一端删除了块或页面**
   - 采用 **Edit-Wins（编辑优先于删除）** 或恢复至可见态策略，避免误删覆盖另一端刚辛苦写下的内容。

### 5.5 移动端网络与电量专项优化
- **附件按需懒加载**：手机端默认仅同步文本 OpLog 与轻量加密缩略图（`.cnblob` 缩略图通常 `< 30KB`）；大尺寸原图、PDF、视频仅在用户点开预览时按需流式下载并缓存本地（支持配置“仅 Wi-Fi 自动预缓存全部附件”与本地附件缓存上限 LRU 清理）；
- **操作聚合防抖**：连续打字时不频繁上传，在编辑停顿 `10 秒` 或切后台/锁屏前将同块的多次 `sync_ops` 压缩合并为单个 `.cnpack`（通常仅几 KB）；
- **后台断点续传与退避重试**：弱网或切出 App 中断上传时，因每个包与附件均幂等，恢复网络后按指数退避（2s / 5s / 15s / 60s）自动续传。

---

## 6. 本地定时快照备份与导入导出规范

- **本地加密快照（`.cnote-vault`）**：
  - 支持在设置中配置每日/每周自动快照至本机第二磁盘或移动硬盘；
  - 备份包直接打包 `vault.meta` + 通过 SQLite Online Backup API 生成的一致性 `vault.db` 加密快照 + 增量/全量 `blobs/`，全程无需解密即可完成冷备份，安全高效。
- **数据主权与导入导出（`cn-port`）**：
  - **导出 Markdown**：遍历页面树生成嵌套文件夹 + `.md` 文件 + `assets/` 相对路径附件；普通表格无损转为 GFM 表格；双向链接转为标准相对路径 `[标题](./path.md)` 或可选 `[[标题]]`；
  - **导入 Notion ZIP / Markdown 文件夹**：自动清洗 Notion 导出文件名中的 32 位哈希后缀，还原页面父子层级、将内嵌 CSV 转回普通表格块、自动把本地图片加密吸入 `blobs/` 并重写引用。
