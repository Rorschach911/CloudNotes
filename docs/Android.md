# CloudNotes 安卓安装包

## 从 GitHub Actions 下载

1. 登录 GitHub，打开 [CloudNotes Android APK](https://github.com/Rorschach911/CloudNotes/actions/workflows/android-apk.yml)，选择目标提交上构建成功的记录。
2. 在该次运行的 **Artifacts** 区域下载 `CloudNotes-Android-arm64-…` 并解压。压缩包中有一个 APK 和同名的 SHA-256 文件，保留 7 天。在 Mac 上可进入解压后的目录运行 `shasum -a 256 -c ./*.apk.sha256`，同时与运行摘要中的哈希值核对。
3. 将 APK 传到支持 ARM64 的安卓手机，用文件管理器打开，按系统提示完成安装。如果临时允许该文件管理器安装应用，安装后可收回权限。
4. 启动后可选择「本地使用」或「连接服务器」。连接服务器时填写服务入口，例如 `https://notes.example.org`，不要加 `/api` 或 `/mcp`。在受信局域网或 VPN 下也可以使用私网 IP 和端口，HTTP 本身不加密。连接 NAS 时按系统提示允许局域网访问。用服务器账号登录，确认笔记和附件可用。

**请先用测试账号体验。** 每次 Actions 构建都使用独立的临时测试密钥，签名不同的 APK 不能互相覆盖。卸载会清除本机应用数据。如果手机已安装旧包或有本地笔记，先确认笔记所在位置，完成导出并验证可恢复后再考虑卸载。服务器和本地保险库分别保存数据。

## 触发及产物范围

[工作流](../.github/workflows/android-apk.yml)在推送到 `build/android-apk` 分支时运行。工作流进入默认分支后，也可使用 GitHub 上的 **Run workflow** 按钮。当前构建使用只读仓库权限，只上传验签通过的 APK 和校验文件。公开仓库的工作流产物可由有读取权限的登录用户下载。工作流不创建 Release，不上传签名密钥。

## 本地构建

安装 Node.js 22、pnpm 10、稳定版 Rust 和 [Tauri Android 先决条件](https://v2.tauri.app/start/prerequisites/)。在 SDK Manager 中安装 Android SDK Platform 37.0（`platforms;android-37.0`）、Platform Tools、Build Tools 36.0.0、Command-line Tools 及 NDK 28.2.13676358。CI 使用 JDK 17。以下示例使用 macOS 默认安装路径。

```sh
export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
export ANDROID_HOME="$HOME/Library/Android/sdk"
export NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
export PATH="$JAVA_HOME/bin:$ANDROID_HOME/platform-tools:$PATH"
rustup target add aarch64-linux-android
pnpm install --frozen-lockfile
pnpm android:test
pnpm android:apk --mode debug --targets aarch64
```

项目会准备 Tauri 原生工程，安装应用图标和 Android Keystore 桥接，打包内置前端，并检查包名、网络权限、原生库、对齐和签名。输出目录为 `target/mobile/android/`。这里的 `debug` 仅表示使用临时测试密钥，应用无需连接开发电脑。其他架构需先安装相应的 Rust 目标。命令行接受逗号分隔的 `aarch64,armv7,i686,x86_64` 子集。

## 使用长期密钥

长期使用前，请按照 [Android 应用签名指南](https://developer.android.com/studio/publish/app-signing)创建并离线备份专用 keystore。使用本机安全的凭据管理工具给当前进程提供以下环境变量。

| 变量 | 用途 |
| --- | --- |
| `ANDROID_KEYSTORE_PATH` | keystore 的绝对路径，保存在仓库之外 |
| `ANDROID_KEY_ALIAS` | 签名密钥的别名 |
| `ANDROID_KEYSTORE_PASSWORD` | 密钥库口令 |
| `ANDROID_KEY_PASSWORD` | 密钥口令，省略时沿用密钥库口令 |

在仓库根目录运行 `pnpm android:apk --mode release --targets aarch64`。也可通过安全的环境注入 `ANDROID_KEYSTORE_BASE64` 替代路径，两者只能选一。不要把密钥和口令写入 Git、工作流文件或聊天消息。后续安装包应沿用原签名密钥，并递增版本号。
