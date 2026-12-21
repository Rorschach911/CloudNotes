# CloudNotes 详细设计 03 — 默认全库加密与客户端 PIN 锁安全架构

> **文档编号**：DESIGN-03  
> **版本**：v1.0  
> **安全定位**：默认全库加密（Encrypted by Default）+ 零明文落盘 + 双端原生客户端 PIN 锁与隐私遮罩  
> **适用平台**：Windows / macOS / Linux + Android / iOS

---

## 1. 威胁模型与安全边界

| 风险场景 | 防护目标 | 实现机制 |
| :--- | :--- | :--- |
| **设备丢失 / 硬盘被拆 / 本地文件被拷贝** | 无法读取任何笔记正文、标题、图片、PDF、缩略图或搜索词 | 全工作空间默认 SQLCipher 全库加密 + `.cnblob` 分块 AEAD 加密 + FTS5 内置加密 |
| **云盘账号泄露 / NAS 被入侵** | 云端攻击者仅见不透明密文与随机 ID，无法解密或篡改 | 客户端加密后上传（E2EE）+ AAD 绑定防文件替换与截断 |
| **离座防窥 / 他人借用电脑或手机** | 毫秒级隐藏全部内容，任务栏/多任务后台缩略图不泄密 | 客户端 PIN 锁 + OS 锁屏/后台联动 + 窗口标题隐藏 + Android `FLAG_SECURE` / iOS 模糊遮罩 |
| **本地明文残留取证** | 查看加密图片/PDF/视频后磁盘无临时明文残留 | `cn-blob://` 内存流式解密协议 + SQLite `secure_delete` + 外部打开受控清空 |
| **密码修改与遗忘风险** | 改密不重加密海量附件；忘记主密码有唯一离线救生索 | 信封加密（Wrapped DEK）+ 首次初始化强制生成 24 词离线恢复密钥 |
| **明确边界（不做过度承诺）** | 已感染 rootkit/内核木马的设备在**用户主动解锁使用期间**的实时截屏与内存转储不在应用层可根治范围内 | 提供 Windows 防截屏开关（`WDA_EXCLUDEFROMCAPTURE`）与锁屏即清内存密钥以最大限度缩窄暴露窗口 |

---

## 2. 默认全库加密架构与密钥派生体系（`cn-crypto`）

### 2.1 密钥层级与信封加密设计

系统所有新建工作空间**默认强制全库加密**。采用**信封加密（Envelope Encryption）+ 域隔离派生子密钥（Domain-Separated HKDF）**体系，兼顾最高安全强度、跨平台一致性和修改密码的瞬时体验。

```mermaid
flowchart TD
    MP["用户主密码 (Master Password)"]
    RK["24词离线恢复密钥 (Recovery Kit, 256-bit)"]
    Salt["空间随机 Salt (32 Bytes)"]

    MP --> Argon["Argon2id KDF\n(m=64MiB, t=3, p=2)"]
    Salt --> Argon
    Argon --> KEK_PW["KEK_password (256-bit)"]

    RK --> HKDF_RK["HKDF-SHA256"]
    Salt --> HKDF_RK
    HKDF_RK --> KEK_RK["KEK_recovery (256-bit)"]

    DEK["工作空间随机主数据密钥 DEK (256-bit)\nRust Zeroizing<[u8; 32]>"]

    KEK_PW --> Wrap1["AES-256-GCM 包裹\n-> wrapped_dek_password"]
    DEK --> Wrap1
    KEK_RK --> Wrap2["AES-256-GCM 包裹\n-> wrapped_dek_recovery"]
    DEK --> Wrap2

    DEK --> HKDF_Sub["HKDF-SHA256 域隔离子密钥派生"]
    HKDF_Sub --> DBKey["DB_KEY (256-bit)\nSQLCipher vault.db 全库加密"]
    HKDF_Sub --> BlobMaster["BLOB_MASTER_KEY (256-bit)\n再按 blob_id 派生单文件密钥 FILE_KEY"]
    HKDF_Sub --> SyncKey["SYNC_KEY (256-bit)\n云同步增量包 .cnpack / 快照加密"]
    HKDF_Sub --> NodeKey["NODE_WRAP_KEY (256-bit)\n单页二次加密扩展"]
```

### 2.2 关键密码学参数规范（桌面 + 手机全平台统一）
1. **KDF 参数（`Argon2id`）**：
   - `m_cost = 65536`（64 MiB 内存消耗）、`t_cost = 3`（迭代 3 轮）、`p_cost = 2`（2 线程并行）、输出 `32 Bytes`；
   - **跨平台权衡**：64 MiB 在现代桌面端耗时约 `180~300ms`，在 iOS/Android 主流机型耗时约 `400~650ms` 且远低于移动端内存警戒线，确保桌面建库后手机端可直接流畅解包；所有参数均明文记录在 `vault.meta` 中以支持未来平滑升级。
2. **多工作空间密钥协同体验（安全与顺手平衡）**：
   - **默认模式（跟随账号主密码）**：所有常规工作空间（如“工作”、“个人”、“知识库”）各自拥有**完全独立的随机 `DEK` 与 `Salt`**，但默认由同一个用户主密码解包——用户解锁一次即可无缝切换常规空间，且单个空间泄露不影响其他空间。
   - **高密级独立密码模式（可选）**：对“机密证件/财务”等高敏空间，可单独设置**独立空间密码**；未切入时其 DEK 不加载入内存，切入时需二次验证，切出后自动清零锁定。
3. **内存安全规范**：
   - Rust 端所有密钥结构体、密码明文、解密临时缓冲区全部包裹 `zeroize::Zeroizing<T>` 或实现 `ZeroizeOnDrop`，在释放、锁定、切空间或发生错误时自动覆写物理内存为零；
   - **绝对禁止**将 `DEK`、`DB_KEY`、`SYNC_KEY` 通过 Tauri IPC 发送给前端 JavaScript/WebView 层，前端全程无密钥接触权限。

---

## 3. 核心加密文件格式规范

### 3.1 `vault.meta` 工作空间加密头（JSON）

```json
{
  "format_version": 1,
  "workspace_id": "01JFT8X9K2M4N6P8Q0R2S4T6V8",
  "key_mode": "shared_master",
  "cipher_suite": "AES-256-GCM",
  "kdf": {
    "algorithm": "argon2id",
    "version": 19,
    "m_cost_kib": 65536,
    "t_cost": 3,
    "p_cost": 2,
    "salt_b64": "<32字节随机Salt Base64>"
  },
  "wrapped_dek_password": {
    "nonce_b64": "<12字节随机Nonce>",
    "ciphertext_b64": "<32字节DEK + 16字节GCM Tag>"
  },
  "wrapped_dek_recovery": {
    "nonce_b64": "<12字节随机Nonce>",
    "ciphertext_b64": "<32字节DEK + 16字节GCM Tag>"
  },
  "created_at": 1797820800000,
  "password_rotated_at": 1797820800000
}
```
- **AAD 强绑定**：包裹 DEK 时将 `aad = "cn-v1-dek-pw:" || workspace_id`（恢复密钥为 `cn-v1-dek-rk:`）输入 GCM，防止将空间 A 的密钥头替换到空间 B。

### 3.2 SQLCipher 加密数据库配置
打开 `vault.db` 后必须按严格顺序执行以下 PRAGMA：

```sql
PRAGMA key = "x'<64位小写Hex编码的DB_KEY>'";   -- 直接传入经 Argon2id+HKDF 派生的 256-bit 原始密钥，跳过 SQLCipher 内置低速 PBKDF2
PRAGMA cipher_page_size = 4096;
PRAGMA cipher_hmac_algorithm = HMAC_SHA512;
PRAGMA cipher_memory_security = ON;            -- 释放数据库页内存前自动清零
PRAGMA journal_mode = WAL;                     -- 并发读写高性能，WAL 日志自动同级加密
PRAGMA synchronous = NORMAL;
PRAGMA secure_delete = ON;                     -- 删除/更新文本时覆写数据库空闲页，防删除残留恢复
PRAGMA foreign_keys = ON;
```
> 校验密码正确性：执行 `SELECT count(*) FROM sqlite_master;` 若报错则立即判定解密失败。

### 3.3 `.cnblob` 流式分块加密附件容器（支持大视频/PDF 随机拖拽）

所有图片、缩略图、PDF、音视频、文档附件均采用统一分块加密格式，彻底杜绝一次性将 500MB 视频读入内存解密的问题：

```text
+-----------------------------------------------------------------------+
|                       固定 64 字节文件头 (Header)                      |
+-------------------+--------+-----------+--------------+---------------+
| Magic (8B)        | Ver/Alg| ChunkExp  | NoncePrefix  | PlainSize     |
| "CNBLOB\x01\x00"  | (2B)   | (1B=16)   | (8B 随机)    | (8B u64 LE)   |
+-------------------+--------+-----------+--------------+---------------+
| BlobContextHash (16B: SHA256(workspace_id || blob_id)[0..16])         |
| Reserved (21B 填零)                                                   |
+-----------------------------------------------------------------------+
| Chunk 0: Ciphertext (<= 65536 B) + AES-GCM Tag (16 B)                 |
| Chunk 1: Ciphertext (<= 65536 B) + AES-GCM Tag (16 B)                 |
| ...                                                                   |
| Chunk N-1: Ciphertext (末块实际字节数) + AES-GCM Tag (16 B)            |
+-----------------------------------------------------------------------+
```

- **单文件独立密钥**：`FILE_KEY = HKDF-SHA256(ikm = BLOB_MASTER_KEY, salt = blob_id, info = "cn-v1-blob")`；
- **分块大小**：默认 `2^16 = 65,536 Bytes`（64 KiB），每个加密块固定占 `65,552 Bytes`（末块除外）；
- **无碰撞 Nonce**：第 `i` 块的 12 字节 Nonce = `NoncePrefix (8B) || i.to_be_bytes() (4B)`，单文件最高支持 `2^32 * 64 KiB = 256 TB` 绝不重复；
- **防替换防截断 AAD**：第 `i` 块加密时的附加认证数据 `AAD = Header[0..43] || i.to_be_bytes() || is_final_chunk (1B)`。若云端文件被恶意调包、调换块顺序或截断尾部块，GCM Tag 校验将立即报错拒绝解密；
- **HTTP Range 随机定位**：当 `cn-blob://` 收到 `Range: bytes=start-end` 请求时，直接计算 `start_chunk = start / 65536`，物理文件偏移 `offset = 64 + start_chunk * 65552`，仅读取并解密所需分块返回给 `<video>` 或 PDF.js，内存占用恒定极低。

### 3.4 修改主密码与离线恢复密钥流程
- **瞬时修改主密码**：验证旧主密码解出 `DEK` → 生成全新 32B `Salt` → 用新主密码经 Argon2id 派生新 `KEK` → 重新包裹 `DEK` 生成新 `wrapped_dek_password` → 写入 `vault.meta.tmp` + `fsync` + 原子重命名替换 `vault.meta` → 触发同步更新云端 `vault.meta`。整个过程耗时 `< 500ms`，**无需重加密数据库与任何附件**。
- **首次初始化恢复密钥引导**：首次设置主密码时，系统强制生成 24 个英文助记词（256-bit 熵），支持“复制”与“导出可打印 PDF 恢复卡”，并要求用户随机回填其中 3 个位置的单词通过验证后方可完成初始化，避免遗忘密码造成不可逆数据丢失。

---

## 4. 防明文泄露全链路管控清单

| 环节 | 潜在泄露隐患 | 强制防护措施 |
| :--- | :--- | :--- |
| **图片 / PDF / 音视频预览** | 传统软件先解密到系统 `%TEMP%` 目录再用组件打开 | 全部走 Tauri 自定义协议 `cn-blob://`，Rust 内存流式解密直出响应，**零磁盘临时文件** |
| **外部软件打开加密附件** | 如需用本地 Word/Excel 编辑加密文档，外部程序无法直接读 `.cnblob` | 1. 弹出显式风险提示框，经用户确认后仅解密至应用受控 `temp_external/<session>/`；<br>2. 监控文件修改回写重新加密；<br>3. 检测到锁定/退出时自动尝试随机覆写并删除该目录，下次冷启动时兜底扫描清理残留 |
| **全文检索索引** | 外置搜索引擎生成明文倒排索引目录 | 全部收敛于 SQLCipher 内置 FTS5 表，与业务数据同等加密 |
| **缩略图与网页书签图** | 缓存目录残留明文 `.jpg`/`.png` 预览图 | 缩略图与书签图标全部按 `.cnblob` 加密存入 `blobs/` |
| **日志与崩溃转储** | 异常日志打印 SQL 参数或用户输入正文 | 日志系统严格白名单脱敏，严禁打印正文、搜索词、路径原始文件名与任何密钥；Release 版禁用明文完整内存 Dump |
| **剪贴板残留** | 复制了敏感笔记中的账号/证件号后遗忘 | 提供安全选项：“触发 PIN 锁时自动清空剪贴板”与“复制敏感内容后 60 秒自动清除剪贴板” |

---

## 5. 客户端 PIN 锁与跨平台隐私防护（`cn-security`）

客户端 PIN 锁采用**“前端遮罩 + Rust 后端强制门禁 + 原生系统隐私屏蔽”**三层纵深防御，确保锁定状态绝对不可绕过。

### 5.1 三态安全状态机

```mermaid
stateDiagram-v2
    [*] --> DeepLocked: 应用冷启动 (若已启用 PIN/全库加密)

    DeepLocked --> Unlocked: 1. 主密码直接解锁\n2. PIN/生物识别 + OS 钥匙串解包 KEK
    Unlocked --> QuickLocked: 手动快捷键/按钮锁屏\n或闲置超时/切后台/最小化
    Unlocked --> DeepLocked: 开启“即时深度锁定”\n或系统休眠/合盖/系统锁屏 (Win+L)

    QuickLocked --> Unlocked: 输入正确 PIN 或生物识别 (毫秒级秒开)
    QuickLocked --> DeepLocked: 轻量锁宽限期到期 (默认 15 分钟)\n或触发系统睡眠事件\n[立即清零内存全部 DEK 并关闭 SQLCipher]

    DeepLocked --> LockoutCooldown: PIN 连续失败 >= 5 次
    QuickLocked --> LockoutCooldown: PIN 连续失败 >= 5 次
    LockoutCooldown --> DeepLocked: 冷却倒计时结束 (失败>=10次禁用PIN, 强制主密码/恢复密钥)
```

### 5.2 Rust 后端门禁强制拦截（Defense in Depth）
PIN 锁**绝不仅仅是一层前端遮罩 DIV**：
- `cn-security` 在 Rust 核心层维护原子状态 `LockState::{Unlocked, QuickLocked, DeepLocked}`；
- 除白名单命令（`get_lock_status`、`unlock_with_pin`、`unlock_with_password`、`unlock_with_biometric`、`quick_capture_blind_enqueue`）外，**所有涉及笔记数据、搜索、附件、同步的 IPC 命令及 `cn-blob://` 协议处理器均强制经过 `SecurityGuard` 校验**；
- 只要 `LockState != Unlocked`，Rust 层无条件返回 `AppError::ClientLocked`，拒绝吐出任何字节数据。

### 5.3 PIN 锁与全库加密（OS 钥匙串）协同机制
为了做到“**安全上等同全库加密，体验上支持 6 位 PIN 或指纹/面容秒开**”，采用以下双层凭证托管设计：
1. **最高安全模式（无钥匙串托管）**：每次冷启动或进入 `DeepLocked` 后必须输入主密码解包 `DEK`；日常短时离座使用 `QuickLocked` + PIN 锁保护界面。
2. **推荐日常模式（PIN / 生物识别 + OS 硬件密钥库协同）**：
   - 用户首次开启“允许 PIN / 生物识别解锁加密库”时，验证一次主密码；
   - Rust 生成一个随机 `DeviceSecret`（存入操作系统原生安全存储：Windows Credential Manager/DPAPI、macOS Keychain、Android Keystore、iOS Keychain），用 `HKDF(DeviceSecret, PIN_Hash)` 包裹一份本地 `KEK_password` 副本保存在 `security.meta` 中；
   - **安全保障**：单靠窃取磁盘上的 `security.meta` 缺少 `DeviceSecret` 无法破解；单靠未授权访问设备又被本地 PIN 码与防暴破策略挡住；一旦设备丢失或连续输错 10 次 PIN，系统**立即销毁 OS 钥匙串中的 `DeviceSecret` 托管副本**，强制退回完整的 Argon2id 主密码或 24 词恢复密钥验证！

### 5.4 桌面端与手机端原生锁定触发与隐私遮罩矩阵

| 能力项 | Windows 桌面端 | macOS / Linux 桌面端 | Android 手机端 | iOS 手机端 |
| :--- | :--- | :--- | :--- | :--- |
| **手动一键锁** | 全局/应用内热键 `Ctrl+Shift+L` + 标题栏锁按钮 + 托盘右键 | `Cmd+Shift+L` + 标题栏 + 菜单栏托盘 | 顶栏锁按钮 / 底部菜单快捷锁 | 顶栏锁按钮 / 底部菜单快捷锁 |
| **闲置自动锁** | `GetLastInputInfo` 轮询监听（1/3/5/15/30/60 分可选） | macOS `CGEventSource` / Linux DBus Idle | 应用内无触控计时器 | 应用内无触控计时器 |
| **系统事件自动锁** | 监听 `WM_WTSSESSION_CHANGE` (`Win+L` 锁屏) 与 `WM_POWERBROADCAST` (休眠/睡眠) | 监听 `screensDidSleep` / `sessionDidResignActive` / DBus ScreenSaver | 监听 `Lifecycle.ON_STOP` 切后台（可配宽限期 0s / 30s / 1m，防切微信复制验证码被秒锁） | 监听 `didEnterBackground`（可配宽限期 0s / 30s / 1m） |
| **最小化/后台防窥遮罩** | 1. 全窗口切入不透明锁屏页；<br>2. 强制修改窗口标题为 `CloudNotes - 已锁定`（防止任务栏与 `Alt+Tab` 暴露笔记标题）；<br>3. 可选开启 `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` 防截屏/防任务栏缩略图抓取 | 切换纯色/高强度遮罩视图并隐藏窗口标题；最小化前主动重绘锁屏态 | 原生 Activity 设置 **`WindowManager.LayoutParams.FLAG_SECURE`**（可设置项，默认开启），多任务后台自动显示纯黑/空白并禁止系统截屏 | 在 `willResignActive` 瞬间在原生 `UIWindow` 最顶层插入全屏 `UIVisualEffectView` 高斯模糊+Logo 遮罩，确保 iOS 后台快照完全模糊 |
| **生物识别解锁** | **Windows Hello**（指纹/人脸/设备 PIN，`UserConsentVerifier`） | **macOS Touch ID**（`LocalAuthentication`） | **Android `BiometricPrompt`**（指纹/强人脸，绑定 Keystore） | **Face ID / Touch ID**（`LAContext`） |
| **通知隐私脱敏** | 锁定时隐藏提醒标题，仅显示“有待办提醒，请解锁查看” | 同左 | 同左（设置 `VISIBILITY_PRIVATE`） | 同左 |

### 5.5 防暴力破解与忘记 PIN 恢复
- **PIN 格式**：支持 4 位数字、6 位数字（默认推荐）、或 6~16 位字母数字自定义 PIN；输入满固定位数后自动校验，无需按回车。
- **阶梯防暴破策略**（计数持久化至经 HMAC 防篡改保护的 `security.meta`）：
  - 第 `1~4` 次错误：输入框抖动清空，立即允许重试；
  - 第 `5~7` 次错误：强制锁定冷却 `30 秒`；
  - 第 `8~9` 次错误：强制锁定冷却 `5 分钟`；
  - 第 `10` 次错误：**立即撤销 PIN 快捷解锁资格并清除本地钥匙串缓存**，必须输入完整**主密码**或 **24 词离线恢复密钥**解锁后，方可重新设置新 PIN。
- **个人防误毁保护**：默认**不开启**“输错自动擦除数据”，避免儿童或他人误按导致唯一本地数据丢失。
- **锁定时全局闪念“盲投模式”（可选开关）**：桌面端处于锁定态时，若用户希望临时记录一句灵感，可选择“仅允许向独立加密缓冲区盲写新条目（不展示任何历史笔记），待下次解锁后自动归入收集箱”，或直接选择“锁定时完全禁用全局闪念”。
