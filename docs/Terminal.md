# 从终端登录 CloudNotes Web

使用仓库中的 `scripts/cloudnotes-cli.py` 登录 Web 账号，查看在线设备、更新登录密码或下载整站加密备份。在自己的电脑上运行即可，无需在群晖或 Docker 容器中安装 Python。`login` 只验证账号登录。查看设备、主动修改密码或下载备份时，脚本会检查会话是否已解锁。登录后已解锁的会话无需再输入 PIN。

## 准备

在项目根目录打开交互终端，使用 Python 3.10 或更高版本创建独立环境。下面的命令适用于 macOS 和 Linux。

```sh
python3 -m venv ~/.cloudnotes-cli
~/.cloudnotes-cli/bin/python -m pip install --upgrade Pillow
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py --help
```

## 登录和查看设备

将示例地址换成自己群晖反向代理对外提供的 HTTPS 根地址。证书必须受本机信任。请直接使用最终地址，脚本会拒绝重定向，以及非回环地址的明文 HTTP 连接。

```sh
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com devices
```

1. 默认使用密码登录。输入用户名或已验证邮箱及登录密码。内置管理员的初始用户名为 `admin`。密码输入不回显。
2. 终端以字符图显示加法验证码。输入计算结果，直接按回车可换题。若图案换行，先加宽终端再换题。
3. 同时要求密码和 Authenticator 时，可在密码验证后的提示中输入动态验证码或一份未使用的账号恢复码。恢复码只能用一次。
4. 使用初始密码或重置密码时，如系统要求改密，先按提示输入并确认新密码。新密码至少 12 个字符，大写字母、小写字母、数字、标点中至少包含三类。修改后该账号的其他登录会话将失效。
5. 如提示设置或解锁，输入 6 位数字 PIN。首次设置需再输入一次确认。此时终端会**仅显示一次 24 个恢复词**。请按顺序离线保存，避免录屏、日志和共享终端。初始化时禁止重定向输出。旧版保险库请先在 CloudNotes 客户端完成 PIN 迁移。

设备列表会显示账号、最近活跃时间（终端本地时区）和客户端名称。当前终端会话标记为“当前”。若只希望验证登录凭据，可将 `devices` 换为 `login`。每次命令结束会自动注销，密码、验证码、Cookie 和会话凭据均不写入文件。如果网络中断导致无法确认注销，可在 Web 端设备列表中撤销对应的 CloudNotes CLI 会话。

### 选择登录方式

`--method` 可从已启用的 `password`、`totp`、`key` 中任选一项开始。启用两项时，第一项通过后会自动提示完成另一项。也兼容原来的 `password+totp`、`password+key`、`totp+key` 命令。使用密钥时，可用 `--key-file` 指定下载的文件，也可按提示粘贴密钥。仅用密钥登录时，无需输入用户名或加法结果。

```sh
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com devices --method totp
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com devices --method key --key-file "$HOME/cloudnotes-login.cnkey"
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com devices --method password+key
```

命令行按服务器分别记住上次成功登录的用户名。下次提示输入账号时，直接回车即可复用。通过 `--key-file` 登录成功后，脚本在 `~/.cloudnotes-cli-logins/` 记录文件路径和校验指纹，不复制密钥内容。下次选择密钥登录或同一账号的第二步需要密钥时，会自动读取该文件。文件移动或被替换后，请重新指定 `--key-file`。手动粘贴的密钥不会保存。

第一条命令复用密钥文件。第二条命令在本机清除该服务器的登录记录，保留原文件，无需连接服务器。

```sh
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com login --method key
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com forget
```

无法使用常规登录方式时，追加 `--method words`，按提示输入用户名及指定位置的 3 个恢复词。恢复词登录后，查看设备和管理账号仍需 PIN。主动修改登录密码还需提供当前密码。

管理员可查看全部账号的登录设备。任何用户都可以主动修改自己的账号密码。

```sh
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com devices --all
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com password
```

如果服务只在本机调试，可使用 `http://127.0.0.1:8080`。开启 Secure Cookie 时，请始终使用 HTTPS。

## 管理员导出整站加密备份

下面的命令会在服务器上创建一份新备份，并将其下载到本机已有目录。创建备份会按服务器的保留数量轮换旧文件。若只需下载最新的已有备份，或创建后下载中断，使用第二条命令。

```sh
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com backup --output "$HOME/Downloads"
~/.cloudnotes-cli/bin/python scripts/cloudnotes-cli.py https://notes.example.com backup --latest --output "$HOME/Downloads"
```

下载目录默认为当前目录。建议使用本地磁盘上支持硬链接的目录。脚本检验文件长度后才生成最终的 `.cnserver` 文件，并拒绝覆盖同名文件。恢复另需原始安装密钥，请与备份分开保管。详见[整站备份与恢复](Backups.md)。
