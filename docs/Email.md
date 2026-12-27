# CloudNotes 邮箱绑定和找回密码

## 服务器配置

在源码部署的 `.env` 或离线部署的 `cloudnotes.env` 中追加以下配置，保留原有安装密钥和管理员初始密码。将示例主机、发件地址和凭据换成邮件服务商提供的值。

```dotenv
CLOUDNOTES_SMTP_HOST=smtp.example.com
CLOUDNOTES_SMTP_FROM=cloudnotes@example.com
CLOUDNOTES_SMTP_TLS=starttls
CLOUDNOTES_SMTP_PORT=587
CLOUDNOTES_SMTP_USERNAME=cloudnotes@example.com
CLOUDNOTES_SMTP_PASSWORD='replace-with-smtp-app-password'
```

- `CLOUDNOTES_SMTP_HOST` 填写与服务器证书匹配的主机名。`CLOUDNOTES_SMTP_FROM` 填写一个服务商允许的纯邮箱地址。
- `starttls` 强制升级到 TLS，默认端口为 587。使用隐式 TLS 时填写 `tls`，默认端口为 465。留空端口会使用对应的默认值。
- 支持 SMTP 授权码。若使用无需认证的受信任邮件中继，同时省略用户名和密码。
- 也可挂载只读密钥文件，将 `CLOUDNOTES_SMTP_PASSWORD_FILE` 设置为容器内的路径。此时请删除 `CLOUDNOTES_SMTP_PASSWORD` 这一行，避免两种来源同时存在。请限制环境文件的访问权限，避免将凭据加入仓库。
- 使用 Docker Compose 部署时，在部署目录执行 `docker compose up -d` 应用配置。直接运行服务端程序时，向进程传入相同环境变量并重启服务。

未配置 SMTP 时仍可登录。邮件功能会在发送时提示联系管理员。排查投递问题时请检查邮件服务商的发信记录、账户授权、服务器的出站端口及垃圾邮件目录。

## 绑定邮箱

在账号设置中输入当前登录密码和邮箱，发送验证码。在发起绑定的同一会话中填写邮件里的 6 位验证码。验证成功后可使用该邮箱作为登录名。一个邮箱只能绑定一个账号。重新绑定时，原邮箱会保留到新邮箱验证成功。

## 找回密码

1. 在登录页选择找回密码，填写用户名，再填写绑定邮箱或 Authenticator 的 6 位动态验证码。两种方式都需要已绑定且可访问的邮箱。
2. 系统向已绑定邮箱发送 4 位验证码。在原页面输入完整的 4 位数字，保留开头的零。
3. 验证成功后，系统另发一封包含临时密码的邮件。邮件服务器接受该邮件且账号状态未发生变更后，旧密码失效，原会话和 MCP 授权撤销。临时密码有效期为 15 分钟，请按原登录方式登录并立即修改密码。重置保留原有登录方式组合及 PIN 设置。

绑定和找回的邮箱验证码均在 10 分钟内有效，每个验证码最多可尝试 5 次。每个账号和收件地址每 60 秒可申请一次验证码。重新申请会替换上一次同类验证码。服务器重启、账号信息变更或验证码过期后，请重新申请。

系统使用一次性 Authenticator 验证码。验证码通过验证后即被消费，即使随后邮件发送失败，也请等待新的动态验证码再试。临时密码邮件发送失败时，系统保留原密码。SMTP 接受邮件后仍可能延迟投递，若收件时密码已过期，请重新发起找回。
