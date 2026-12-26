# CloudNotes 通用服务器 · 单容器部署

一个 Linux 容器提供浏览器界面、客户端 API、账号管理、SQLCipher 数据库和定时备份，无需单独部署数据库。可以运行在群晖 Container Manager、普通 Linux Docker 主机或使用 Linux 容器的 Docker Desktop 上。在线镜像包含 `linux/amd64` 和 `linux/arm64` 两种架构，Docker 自动选择对应版本。离线安装请按服务器的处理器架构选包，与客户端操作系统无关。

在 macOS、Windows、iOS、Android 客户端选择「连接服务器」，输入同一台服务器的根地址，使用服务器账号登录。「本地使用」继续使用设备自己的笔记库。切换模式不会把本机笔记自动导入服务器。请勿把桌面应用的数据目录挂入容器。

解锁期间，服务器能读取笔记、附件和主密码。请信任服务器管理员和部署的镜像，并在跨设备使用时启用 HTTPS。Web 端的信任边界与桌面端的端到端加密同步不同。

## 离线安装和升级

**已有部署先看这里。** 新版可沿用原来的 Compose 项目、安装密钥、端口、备份目录和数据卷。先备份整个数据卷、配置和旧镜像，再导入新版 `.tar`。只把原项目的 `image` 改为新包内 `docker-compose.yml` 的镜像名，重建服务。请勿用新模板覆盖原部署或重新运行初始化脚本。更换项目名或数据卷可能让系统显示成首次安装，此时先停止服务并核对原卷。

首次安装按服务器选择压缩包。群晖 DS918+ 和其他 Intel、AMD 主机使用 `amd64`，Apple Silicon 和 64 位 ARM 主机使用 `arm64`。解压后进入含有 `docker-compose.yml` 的目录。包内仅含单架构镜像和安装文件，不含密码、密钥或笔记。

1. 核对 `SHA256SUMS`。Linux 执行 `sha256sum -c SHA256SUMS`，macOS 执行 `shasum -a 256 -c SHA256SUMS`。
2. 在装有 OpenSSL 的电脑上执行 `sh init-web.sh cloudnotes.env`，生成全新的管理员初始密码和安装密钥，单独备份文件。离线模板通过 `env_file` 读取这两项。在线模板使用 `.env`，两种模板的文件名不同。
3. 默认仅监听宿主机 `127.0.0.1:8080`。如需可信局域网或 VPN 访问，可直接将 `docker-compose.yml` 中的端口映射改成 `"192.168.1.10:18080:8080"`，请用服务器实际内网地址替换示例 IP。默认 HTTP 会明文传输凭据，请限制访问范围。对外服务使用 HTTPS 反向代理，并在 `cloudnotes.env` 增加 `CLOUDNOTES_SECURE_COOKIE=true`。
4. 普通 Docker 主机在解压目录执行下方命令。ARM 主机请把文件名中的 `amd64` 改为 `arm64`。群晖在 Container Manager 的「映像」导入 `.tar`，把 `cloudnotes.env` 和 `docker-compose.yml` 放在同一项目目录，选「项目」导入此 Compose 文件，不需要 Web Station。

```sh
docker load -i cloudnotes-server-amd64.tar
docker compose up -d --pull never
docker compose ps
```

5. 访问 `http://服务器内网IP:18080/healthz` 检查服务。客户端填写 `http://服务器内网IP:18080`，不带 `/healthz` 或 `/api`。如果保持默认端口，只能在主机本地访问 <http://127.0.0.1:8080>。

### 本地制作离线包

使用 Python 3 和 Docker，以下命令只在本机生成文件，无需向仓库发布。跨架构构建需要支持目标架构的 Buildx 构建器。ARM 主机可将两条命令里的 `amd64` 一起替换为 `arm64`。

```sh
docker buildx build --platform linux/amd64 --provenance=false --load -t cloudnotes-server:local-amd64 .
python3 scripts/package-server.py cloudnotes-server:local-amd64
```

结果保存在 `target/deploy`，每次发布请使用新标签或传入新目录 `--output`。只打包可信的、通过验证的单平台镜像。安装包与其中的镜像均应私下保管。

## 首次配置私有发布（仓库所有者）

本项目的工作流只向**已存在、可读取且为 Private 的 cloudnotes-web 包**推送。无法确认私有性时只做构建与测试，跳过推送。请检查 Actions 中 registry 作业的提示；工作流成功并不表示包一定已发布。

1. 在本机使用 `docker login ghcr.io -u Rorschach911` 登录。首次建包需要具有 `write:packages` 的 classic PAT。不要把令牌写入仓库或聊天。
2. 先从本机创建一个不含源码、配置和程序的空包，避免公开仓库自动创建应用包。以下命令只需在包不存在时执行一次。

```sh
printf 'FROM scratch\nLABEL purpose=visibility-check\n' | docker build -t ghcr.io/rorschach911/cloudnotes-web:visibility-check -
docker push ghcr.io/rorschach911/cloudnotes-web:visibility-check
```

3. 打开 [GitHub Packages](https://github.com/Rorschach911?tab=packages)，确认 `cloudnotes-web` 显示 **Private**。如显示 Public，请停止。在 Package settings → Manage Actions access 给 `Rorschach911/CloudNotes` 授予 Write 权限。不要把包改为 Public。
4. 在 Actions → CloudNotes Web 选择 main，点击 Run workflow。只有 publish 作业成功才会生成多架构 `dev`。后续 main 推送将自动发布。

## 拉取并启动

在安装了 Docker Compose 和 OpenSSL 的主机上，从本仓库取出 `compose.yaml` 和 `scripts/init-web.sh`，保留对应路径。也可以直接在仓库根目录运行。首次安装使用一个新目录，升级时保留原目录名和 Compose 项目名。

```sh
docker login ghcr.io -u Rorschach911
sh scripts/init-web.sh
docker compose pull
docker compose up -d
docker compose ps
```

私有镜像需要有包读取权限的 GitHub 账号。登录时在密码提示中输入具有 `read:packages` 权限的 classic PAT。参见 [GHCR 身份验证说明](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry#authenticating-to-the-container-registry)。本机没有发布权限也可以从源码构建。

```sh
# 初次安装且还没有 .env 时，先运行 sh scripts/init-web.sh
docker build -t cloudnotes:local .
CLOUDNOTES_IMAGE=cloudnotes:local docker compose up -d --pull never
```

## 首次登录和单用户升级

1. 打开 <http://127.0.0.1:8080>，用户名为 `admin`，初始密码为本机 `.env` 中的 `CLOUDNOTES_PASSWORD`。输入图片中的加法结果。点击图片可以换题，每道题限用一次，有效期两分钟。
2. 升级旧版本时保留数据卷和原安装密钥。原笔记库直接归入管理员账号。旧入口密码不满足新策略时，先用旧密码登录，再按提示修改。账号资料加密保存到 `/data/accounts.enc`，以后修改环境变量不会重置管理员账号。请在首次登录后将初始密码换为独立的登录密码。
3. 新用户首次使用时另设保险库主密码，离线抄录 24 个恢复词。原用户继续使用原主密码。登录密码与保险库主密码分别管理。新密码至少 12 个字符，包含大写字母、小写字母、数字、标点中的至少三类。Web 登录密码最多 256 字节。可另设 6 位数字 PIN 用于快速锁定后的解锁，深锁、重启或新设备仍需主密码。

## 账号管理

- 在设置或锁屏进入「账号管理」。默认不提供自助注册。「用户管理」允许管理员创建账号、设置临时密码、调整配额、停用账号及解除二次认证。用户首次登录必须修改临时密码，可以在「个人账号」自行修改用户名。管理员重置登录密码不会替换保险库主密码。
- 普通用户数据在 `/data/users/<固定账号 ID>`。改名不会移动笔记。配额按工作区文件统计，0 表示不限量。写入前检查现有用量和请求大小，数据库索引、预览图及日志可能产生额外开销。请另留磁盘余量。
- 在「二次认证」确认登录密码，使用 Authenticator 扫码或手动输入密钥，再提交 6 位动态码。保存屏幕上仅显示一次的 8 个恢复码，每个可使用一次。日后登录先验证用户名、密码和加法，再提交动态码或恢复码。绑定用过的动态码不能重复用于登录，请等待下一组。确保 NAS 和手机时间同步。遗失验证器时，普通用户可联系管理员，管理员应保留离线恢复码。
- 在「登录设备」查看或撤销登录。每个账号最多同时保留 24 个登录会话，达到上限时移除最久未活动的一台。不同设备分别解锁。浏览器同一配置的标签页共享 Cookie，换号后原标签页失效。会话最长 12 小时，服务重启后需重新登录。连续 5 次登录失败会触发 30 秒冷却。
- 终端登录和连接服务器的原生客户端使用同一套服务器账号。原生客户端的本地模式使用本机独立凭据。

## 个人 MCP

1. 登录并解锁目标工作区，打开「账号管理 → 个人 MCP」。每个账号同时保留一枚令牌，每枚令牌只授权一个工作区。
2. 按需勾选读取（`read`）、写入（`write`）、导出（`export`）中的一项或多项，并设置有效期，最短 1 分钟，最长 365 天。仅授予客户端完成任务所需的权限。
3. 在受信任的 MCP 客户端中填写服务器根地址加 `/mcp`，并设置 `Authorization: Bearer <令牌>`。服务复用现有端口。反向代理需要转发该请求头，请勿记录令牌。

授权由服务器独立处理，关闭所有终端、锁库、退出登录或重启容器后仍然有效。服务器只为选中的工作区封装数据库密钥。令牌不能登录网页、获取其他工作区或账号的数据、执行系统命令、指定文件路径或管理服务器。写入仅允许新建页面和追加纯文本。导出权限本身就可以获取指定页面的 Markdown 正文。

请使用 HTTPS 或受信的私有网络，避免通过明文 HTTP 传输长期令牌。手动撤销、重新签发、修改登录密码、变更二次认证、重置主密码或停用账号会使原令牌失效。撤销不会删除客户端已取得的内容。授权文件 `mcp-grants.enc` 保存在数据卷中，CloudNotes 整站备份不包含它，恢复后需要重新授权。

## 定时备份

管理员可在「账号管理 → 服务器备份」立即创建、下载加密备份，或配置每日执行时间、固定时区及保留数量。默认未开启，预设为 UTC+8 的 03:00，保留 30 份，最多 90 份。请将安装密钥和备份分开保管，详见[恢复与群晖卷挂载](./Backups.md)。

## 配置与网络

| 变量 | 用途 |
| --- | --- |
| `CLOUDNOTES_PASSWORD` | 首次启动时建立管理员账号的密码。升级保留原值 |
| `CLOUDNOTES_KEY` | 32 字节随机安装密钥，使用 64 个十六进制字符表示。加密凭据存储，必须长期保留 |
| `CLOUDNOTES_IMAGE` | 默认 `ghcr.io/rorschach911/cloudnotes-web:dev`。生产环境建议指定测试过的版本或摘要 |
| `CLOUDNOTES_LISTEN` | Compose 的主机地址和端口，默认 `127.0.0.1:8080` |
| `CLOUDNOTES_DATA_SOURCE` | 默认使用项目命名卷 `cloudnotes-data`。新装时也可指定宿主机绝对目录，事先确保 UID 10001 可读写 |
| `CLOUDNOTES_SECURE_COOKIE` | HTTPS 入口设为 `true`，本机 HTTP 调试默认 `false` |

默认仅在本机提供服务。NAS 或其他设备访问时，建议反向代理将独立 HTTPS 域名的根路径转发到该端口，保留 Host，允许至少 24 MiB 请求体，禁止缓存 API 响应，关闭请求体日志。将 `CLOUDNOTES_SECURE_COOKIE=true` 写入 `.env` 后执行 `docker compose up -d`。也可通过 SSH 转发本机端口访问。不要直接将 HTTP 端口暴露给公网。

应用支持用 `CLOUDNOTES_PASSWORD_FILE` 和 `CLOUDNOTES_KEY_FILE` 指向只读密钥文件。使用文件时，在 Compose 中删除对应的明文环境变量并挂载文件，确保容器内 UID 10001 有读取权限。每项只能选择一种来源。默认 Compose 的环境变量对拥有 Docker 管理权限的人可见。

## 更新与恢复

```sh
docker compose pull
docker compose up -d
docker compose ps
```

- 升级前停止服务，备份整个 `cloudnotes-data` 卷，另外安全备份 `.env` 中的安装密钥。恢复时使用相同密钥、相同挂载点 `/data` 和 UID 10001。同一个卷只运行一个实例。
- 不要重新生成安装密钥或运行 `docker compose down -v`。恢复词可用于重设主密码，不能替代安装密钥或丢失的数据卷。缺失或错误的安装密钥会阻止打开已有保险库。
- 运行健康检查可请求 `GET /healthz`。如启动失败，检查 `docker compose logs cloudnotes`、密钥和卷权限。不要公开粘贴 `.env` 或展开后的 Compose 配置。

## 功能与限制

Web 支持工作空间、文档与文件夹、搜索、标签、快照、回收站、多维表、附件和导出。单附件上限 16 MiB，单次笔记导出上限 64 MiB，整站备份单独通过流式下载传输。Markdown、Word、备份文件由浏览器下载，PDF 使用浏览器打印。导出会生成临时文件，Compose 为 `/tmp` 挂载内存文件系统。下载后的明文文件由用户保管。

编辑器内可将图片插入正文或作为附件。粘贴或拖入的图片默认行内显示，通过「附件」选择可改用文件卡片。上传的视频只保存为附件，下载后查看。粘贴可播放的视频直链，或在视频链接块中放入哔哩哔哩、YouTube 或 Vimeo 链接，可在正文播放。外部内容需要访问对应网站，播放受网络、格式、源站嵌入限制及浏览器安全策略影响。备份中只保存外部视频链接。

系统钥匙串、生物识别、托盘、系统快捷键、宿主机路径导入和 WebDAV/S3 同步由本地模式提供。Web API 只接受明确允许的命令。

## 发布与验证

[CloudNotes Web 工作流](../.github/workflows/docker-publish.yml) 对发往 main 的 PR 执行测试和原生 amd64、arm64 镜像构建，不登录 GHCR。推送 main 或在 main 上手动运行发布 `dev`，正式标签 `vX.Y.Z` 发布对应版本和 `latest`。两种情况都生成 `sha-<12位提交号>`。各平台先推送临时构建标签，测试成功后才合并为一个多架构镜像。工作流仅使用仓库自带的 GITHUB_TOKEN，需允许 Actions 写入 Packages。镜像可见性由 GHCR 单独管理，工作流不会公开包。

```sh
pnpm install --frozen-lockfile
pnpm test
pnpm build
cargo test --locked --workspace
docker build -t cloudnotes:local .
python3 scripts/test-web-image.py cloudnotes:local
```

镜像测试会创建临时卷和随机凭据，在回环端口验证健康检查、图片验证码、MCP 和账号接口鉴权、重建容器后保留账号数据，并清理测试资源。Rust 测试验证登录、二次认证、会话隔离、写入、锁定、迁移与恢复。
