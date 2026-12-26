# CloudNotes Web 整站备份与恢复

只有管理员能配置、创建或下载整站备份。每个 `.cnserver` 文件包含当时的加密账号资料、Authenticator 绑定、备份设置、所有用户的工作区、笔记及附件。它不包含安装密钥、会话、个人 MCP 授权、其他备份或临时文件。通过整站备份恢复后，用户需重新签发个人 MCP 令牌。请分别保管备份与原始 `CLOUDNOTES_KEY`，并保留用户的解锁凭据。丢失安装密钥将无法恢复备份。

## 设置备份

1. 用管理员账号进入 Web 版的备份设置。先手动创建一次备份，再下载到另一台设备，按下文演练恢复。
2. 按需开启每日自动备份。默认关闭，预设为 UTC+8 每天 03:00、保留 30 份。时区为固定 UTC 偏移，夏令时改变时需手动调整。容器停机错过任务，重启后补做一次。
3. 手动和自动备份合计保留 1 至 90 份。每次先写入完整新文件，再逐块验证，成功后才删除超出上限的最旧文件。调低保留数也会在下一次成功备份时生效。每次备份都需要一份完整快照的额外空间，建议选择低峰时段。备份期间其他数据请求会等待，附件较多时可能耗时较长。
4. 如果计划任务失败，检查容器日志、磁盘空间和目录权限。运行中的服务会在 15 分钟后重试。建议定期把最新备份复制到另一块磁盘或远端存储，避免单盘故障导致全部丢失。

默认位置是容器内的 `/data/backups-web`。建议在群晖上为本实例新建独立目录，授予容器用户 `10001:10001` 读写权限。在 `compose.yaml` 的 `services.cloudnotes` 下合并以下配置，保留原来的环境变量和数据卷。

```yaml
environment:
  CLOUDNOTES_BACKUP_DIR: /backups
volumes:
  - /volume1/cloudnotes-backups:/backups
```

调整后执行 `docker compose up -d`。修改目录不会迁移旧备份，新目录下的文件才会参与轮换。多个实例请使用不同目录。

## 离线恢复到新目录

以下命令在 NAS 的 Compose 项目目录执行。假设原安装密钥仍由 Compose 提供，备份在 `/volume1/cloudnotes-backups`。示例中的文件名需要替换为实际文件名。恢复前先在群晖上新建空目录 `/volume1/cloudnotes-restored` 并授予 `10001:10001` 读写权限。保留原数据、原 Compose 配置和原镜像，以便回退。

```sh
docker compose stop cloudnotes
docker compose run --rm --no-deps \
  -v /volume1/cloudnotes-backups:/input:ro \
  -v /volume1/cloudnotes-restored:/restore \
  cloudnotes --restore /input/cloudnotes-1790000000000.cnserver --target /restore
```

命令会校验备份密钥和每个文件，拒绝覆盖已有内容。恢复失败时请勿切换数据目录。保留原配置即可通过 `docker compose up -d` 重新启动旧实例。

成功后将 `compose.yaml` 中原来挂载到 `/data` 的那一行**替换**为 `- /volume1/cloudnotes-restored:/data`，保持容器内路径与原安装一致。Web 服务会在打开账号时将工作区路径指向恢复后的数据目录。如果只做演练，直接重启原实例，不切换挂载。

```sh
docker compose up -d
docker compose ps
docker compose logs --tail=80 cloudnotes
```

用备份时的账号和验证器登录，核对笔记、附件和定时任务。恢复会回退所有账号的密码、启用状态、二次认证及计划设置。重新开放外部访问前请检查授权，尤其是备份之后停用的账号。建议验证通过后立即再做一次备份。
