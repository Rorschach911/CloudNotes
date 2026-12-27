<div align="center">
  <img src="../apps/cloudnotes/src/assets/logo.png" width="88" alt="CloudNotes 图标" />
  <h1>CloudNotes</h1>
  <p>在本机离线写笔记，也可以连接自己的服务器，在电脑和手机上打开同一本笔记。</p>
  <p><a href="../README.md">English</a> · <strong>简体中文</strong> · <a href="Docker.md">容器部署</a> · <a href="NativeBuild.md">四端构建</a></p>
</div>

![雾紫极光主题下的桌面工作区，打开了极光观测手记和摄影清单](images/desktop.png)

*本文截图均采用「雾紫极光」主题，笔记和账号为演示数据。*

[工作台与数据保护指南](Reliability.md) · [备份、恢复与迁移](Backups.md) · [网页剪藏和图片识字](Capture.md)

## 先决定笔记存在哪里

macOS、Windows、iOS 和 Android 共用启动界面。浏览器打开服务器地址即可登录。

| 使用场景 | 本地使用 | 连接服务器 |
|---|---|---|
| 笔记位置 | 当前设备的加密保险库 | 服务器上自己的加密保险库 |
| 打开方式 | 解锁本机保险库 | 先登录服务器账号，再解锁保险库 |
| 离线编辑 | 支持 | 需要保持联网 |
| 多设备访问 | 可配置 WebDAV 或 S3 加密同步 | 在其他设备登录同一台服务器的同一个账号 |
| 备份 | 定时加密备份、归档恢复与新设备接入 | 个人导出、迁移导入和管理员整站备份 |

<div align="center">
  <img src="images/connection.png" alt="启动时选择本地使用或连接服务器" width="64%" />
  <img src="images/mobile.png" alt="手机窄屏下的笔记正文和待办清单" width="23%" />
</div>

已有本机笔记时，选择**本地使用**，用原来的凭据解锁。想访问 NAS 时，选择**连接服务器**，填写服务器根地址，点「测试连接」，再点「前往登录」。可保存多个地址，并选择下次自动连接。客户端只在内存中保留服务器会话，重新打开时可能需要重新登录和验证。

锁屏或设置中的「切换模式或服务器」可以返回选择页。两处笔记各自保存，切换模式不会自动上传、合并或迁移本地内容。本地设置中的 WebDAV 和 S3 用于加密同步，不能填入 CloudNotes 登录地址。

## 用一篇笔记熟悉编辑器

新建保险库会收到三篇可以修改的入门文章。试着记一次旅行，在空行输入 `/` 插入待办清单，再输入 `[[` 关联「摄影清单」。回到摄影清单，可以通过反向链接找到这次旅行。

- 用文件夹、收藏和标签整理页面。分屏对照两篇笔记，按正文搜索，或通过快照和回收站恢复内容。
- 用多维表整理结构化资料。单篇文档可以导出，也可以将整个工作区导出为加密归档。
- 图片可直接放进正文，也可保留为附件。上传的视频只作为附件保存。视频直链和支持嵌入的哔哩哔哩、YouTube、Vimeo 链接可在正文播放。
- 在外观设置中选择亮色、阅读、暗色、雾紫极光或跟随系统。

升级已有保险库时会保留原欢迎页和用户修改，首次解锁补充两篇新教程。教程可编辑、移动或删除，删除后不会在下次登录时重复创建。

## 用一个容器部署服务器

一个 Linux 容器包含 Web 页面、客户端接口、账号管理、加密数据库和备份任务。支持 **AMD64 和 ARM64**，可以部署在群晖、普通 Linux 主机或 Docker Desktop 上。群晖 DS918+ 使用 AMD64 包。四端应用只提供本地使用和连接服务器两种模式。

### 从源码首次安装

在已安装 Docker Compose 和 OpenSSL 的主机上，进入仓库根目录运行以下命令。本地构建无需访问私有镜像仓库。

```sh
sh scripts/init-web.sh
docker build -t cloudnotes-server:local .
CLOUDNOTES_IMAGE=cloudnotes-server:local docker compose up -d --pull never
docker compose ps
```

1. 打开[本机 CloudNotes](http://127.0.0.1:8080)，账号为 `admin`。在新生成的 `.env` 中查看 `CLOUDNOTES_PASSWORD`，输入登录密码和图片中的加法结果。
2. 设置 6 位数字 PIN，把只显示一次的 24 个恢复词按顺序离线保管。在「设置 → 账号管理」修改初始登录密码、创建用户。
3. 局域网或 VPN 访问时，在 `.env` 中设置 `CLOUDNOTES_LISTEN=192.168.1.10:18080`，将示例 IP 换成服务器自己的局域网地址。重新运行上面的 Compose 启动命令。在客户端填写 `http://192.168.1.10:18080`，省略子路径。
4. HTTP 会明文传输凭据和笔记，仅限可信内网。公网访问应配置可信 HTTPS 反向代理并设置 `CLOUDNOTES_SECURE_COOKIE=true`。服务器在解锁期间能够读取笔记，请只连接你信任的服务器。

**升级已有部署时**，先备份数据卷和配置，保留原安装密钥、项目名、端口与挂载路径，只更新镜像。不要再次运行初始化脚本。本地构建的镜像可通过 `.env` 的 `CLOUDNOTES_IMAGE` 固定，避免以后启动时误用其他版本。

[通用 Docker 与群晖离线安装](Docker.md) · [备份与恢复](Backups.md) · [终端登录](Terminal.md)

## 个人权限和管理员权限

| 身份 | 可以管理的内容 |
|---|---|
| 每个用户 | 自己的用户名、密码、验证器、登录设备、保险库安全策略、数据导出和个人 MCP |
| 初始管理员 | 创建或停用用户、设置配额、重置登录凭据、撤销其他用户的设备、整站备份 |
| 服务器运维人员 | 镜像、监听端口、网络与证书、安装密钥、数据卷、离线恢复 |

纯本地模式用 PIN 解锁。服务器账号可选择密码、Authenticator、登录密钥中的一项或两项，双项需要同时通过。登录后仍需 PIN 解锁。旧库首次升级时可用原主密码迁移。详见[账号管理与封禁策略](./Docker.md#账号管理)、[邮箱绑定和找回密码](./Email.md)及[本机解锁](./LocalSecurity.md)。

管理员可以设置每天自动加密备份，最多保留 90 份，超出后滚动淘汰旧备份。请把副本放到另一台设备上，将安装密钥和恢复词分开保管，并在空目录演练恢复。恢复词无法还原已丢失的文件。

### 将 MCP 客户端接入个人服务器账号

![个人 MCP 的工作区、有效期和权限选项](images/mcp.png)

1. 登录服务器并解锁要授权的工作区，打开「设置 → 账号管理 → 个人 MCP」。
2. 选择自己的一个工作区。有效期可设为 **1 分钟至 365 天**，权限可多选，默认 **30 分钟、仅读取**。
3. 生成令牌，保存到支持 [Streamable HTTP](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports) 的可信客户端的密钥管理器中。令牌只显示一次。使用服务器的 `/mcp` 地址，请求头设为 `Authorization: Bearer <令牌>`。建议使用 HTTPS，HTTP 会明文传输令牌和笔记。

| 权限 | 工具 | 允许的操作 |
|---|---|---|
| 读取 | `list_pages`、`search_notes`、`read_page` | 最多列出 100 页，搜索返回最多 20 条结果，单页读取上限为 32,768 个字符 |
| 写入 | `create_page`、`append_text` | 新建页面，或凭页面 ID 追加纯文本。不能覆盖或删除原文 |
| 导出 | `export_page` | 凭页面 ID 返回单页 Markdown，单篇上限 64 KiB，不含附件和引用内容 |

**所有终端关闭后，MCP 仍由服务器提供服务。** 锁库、退出登录和重启容器都不会撤销授权。每个账号同时保留一枚有效令牌。重新生成、主动撤销、修改登录密码或 PIN、变更二次认证或停用账号后，旧令牌失效。通过 CloudNotes 整站备份恢复后，需要重新生成令牌。

服务器按账号 ID 和授权工作区隔离数据。即使是初始管理员的令牌也无法访问别人的笔记。工具会排除已单独加锁、移入回收站的页面及其子页面，不能执行系统命令、读写任意文件、访问任意网址或管理服务器。单独授予导出权限也能获取指定页面的内容，拥有读取权限的客户端也能复制正文，请按需授权。

桌面本地模式下的 MCP 单独配置，仅监听本机回环地址。

## 构建客户端

准备 Node.js 22、pnpm 10、Rust stable 及 [Tauri 平台依赖](https://v2.tauri.app/start/prerequisites/)。桌面安装包需要在对应平台构建。手机端请参阅[四端构建与真机验收](NativeBuild.md)。

```sh
pnpm install --frozen-lockfile
pnpm tauri:dev
pnpm tauri:build
```

构建和测试可独立执行。

```sh
pnpm test
pnpm build
cargo test --workspace --locked
node --test apps/cloudnotes/src-tauri/mobile-bridges/native.test.mjs
```

| 目录 | 作用 |
|---|---|
| [客户端](../apps/cloudnotes) | React 共用界面、Tauri 原生入口 |
| [编辑器](../packages/editor) | TipTap 内容块、双链、表格和媒体 |
| [服务器](../apps/server) | 账号会话、权限、个人 MCP 和整站备份 |
| [Rust 模块](../crates) | 保险库、加密存储、搜索、同步和导入导出 |

[本地安全](LocalSecurity.md) · [总体架构](DESIGN-01-总体架构与编辑器设计.md) · [同步协议](DESIGN-02-数据模型与云同步协议设计.md) · [容器工作流](../.github/workflows/docker-publish.yml)
