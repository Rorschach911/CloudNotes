# CloudNotes Web 单容器部署

Web 版供个人在可信主机上使用。一个 Rust 进程同时提供浏览器界面、API 和 SQLCipher 数据库。它与 Tauri 桌面应用复用业务逻辑，**各自使用独立的笔记库**。请勿把桌面应用的数据目录挂入容器。当前 Web 版不会自动读取或同步桌面上的笔记。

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

打开 <http://127.0.0.1:8080>。初始登录分两步。

1. 从本机 `.env` 中读取 `CLOUDNOTES_PASSWORD` 作为访问口令。它控制谁可以连接这台个人笔记服务器。
2. 首次进入时设置独立主密码，离线保存 24 个恢复词并完成核验。此后用主密码解锁笔记库。安装密钥无需输入浏览器。

每台服务器只允许一个活跃登录会话。新浏览器登录时，原会话失效，笔记库立即深锁。同一浏览器下共享 Cookie 的标签页使用同一会话。默认空闲 5 分钟锁定，访问会话最长 12 小时。连续 5 次访问口令错误会触发 30 秒冷却。退出登录或重启服务器会使会话失效。

## 配置与网络

| 变量 | 用途 |
| --- | --- |
| `CLOUDNOTES_PASSWORD` | 访问口令，至少 16 个字符。可修改后重建容器 |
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

Web 支持工作空间、文档与文件夹、搜索、标签、快照、回收站、多维表、附件和导出。单附件上限 16 MiB，单次导出上限 64 MiB。Markdown、Word、备份文件由浏览器下载，PDF 使用浏览器打印。导出会生成临时文件，Compose 为 `/tmp` 挂载内存文件系统。下载后的明文文件由用户保管。

系统钥匙串、PIN 和生物识别、托盘、系统快捷键、宿主机路径导入、WebDAV/S3 同步和 MCP 继续由桌面端提供。Web API 只接受明确允许的命令。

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

镜像测试会创建临时卷、随机访问口令及安装密钥，在本机回环端口验证登录、笔记写入、锁定、会话失效和重建容器后的数据恢复，最后清理测试资源。
