# CloudNotes Web 单容器部署

Web 版支持在一台可信主机上管理多个独立账号。一个 Rust 进程同时提供浏览器界面、API 和 SQLCipher 数据库。它与 Tauri 桌面应用复用业务逻辑，**各自使用独立的笔记库**。请勿把桌面应用的数据目录挂入容器。当前 Web 版不会自动读取或同步桌面上的笔记。

解锁期间，服务器能读取笔记、附件和主密码。请信任服务器管理员和部署的镜像，并在跨设备使用时启用 HTTPS。Web 端的信任边界与桌面端的端到端加密同步不同。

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
- [终端登录](./Terminal.md)使用同一套服务器账号。[桌面与原生 App 解锁](./LocalSecurity.md)使用本机独立凭据。

## 定时备份

管理员可在「账号管理 → 服务器备份」立即创建、下载加密备份，或配置每日执行时间、固定时区及保留数量。默认未开启，预设为 UTC+8 的 03:00，保留 30 份，最多 90 份。请将安装密钥和备份分开保管，详见[恢复与群晖卷挂载](./Backups.md)。

## 配置与网络

| 变量 | 用途 |
| --- | --- |
| `CLOUDNOTES_PASSWORD` | 首次启动时建立管理员账号的密码。升级保留原值 |
| `CLOUDNOTES_KEY` | 32 字节随机安装密钥，使用 64 个十六进制字符表示。加密凭据存储，必须长期保留 |
| `CLOUDNOTES_IMAGE` | 默认 `ghcr.io/rorschach911/cloudnotes-web:dev`。生产环境建议指定测试过的版本或摘要 |
| `CLOUDNOTES_LISTEN` | Compose 的主机地址和端口，默认 `127.0.0.1:8080` |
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

系统钥匙串、生物识别、托盘、系统快捷键、宿主机路径导入、WebDAV/S3 同步和 MCP 继续由桌面端提供。Web API 只接受明确允许的命令。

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

镜像测试会创建临时卷和随机凭据，在回环端口验证图片验证码、接口鉴权、重建容器后保留账号数据，并清理测试资源。Rust 测试验证登录、二次认证、会话隔离、写入、锁定、迁移与恢复。
