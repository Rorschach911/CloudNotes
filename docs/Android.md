# CloudNotes 安卓安装包

## 正式版原地升级

已安装正式版的设备请保留现有应用和数据。只下载文件名以 `-android-aarch64-release.apk` 结尾的正式包，直接在原设备上打开。系统提示更新时确认安装。若提示签名冲突或要另装一个应用，请取消，核对来源和版本，切勿为升级而卸载旧版或清除数据。

正式包沿用 `app.cloudnotes.desktop` 和原签名证书，每次发布都提高版本码。例如已安装版本码 1002 或 1003 的设备可更新至同签名的 0.2.0（版本码 2000）。应用版本名称可以相同。详情参见 [Android 应用更新规则](https://developer.android.com/google/play/app-updates)。

## 屏幕可用范围

安卓客户端会根据状态栏、导航栏、屏幕开孔和软键盘的位置调整整个页面，登录页、笔记工具栏和弹窗共用同一可用区域。系统切换三键导航、手势导航或横竖屏时自动调整，无需手动设置边距。

在设备上验证时，分别使用三键和手势导航打开顶部菜单与底部设置，横屏检查两侧按钮。编辑笔记时打开并收起键盘，确认编辑工具栏保持可见，收起键盘后页面恢复原高度。

## 从 GitHub Actions 下载

1. 登录 GitHub，打开 [CloudNotes Android APK](https://github.com/Rorschach911/CloudNotes/actions/workflows/android-apk.yml)，选择目标提交上构建成功的记录。
2. 在该次运行的 **Artifacts** 区域下载 `CloudNotes-Android-arm64-release-…` 并解压。压缩包中有一个 APK 和同名的 SHA-256 文件，保留 7 天。在 Mac 上可进入解压后的目录运行 `shasum -a 256 -c ./*.apk.sha256`，同时与运行摘要中的哈希值核对。
3. 将 APK 传到支持 ARM64 的安卓手机，用文件管理器打开，按系统提示完成安装。如果临时允许该文件管理器安装应用，安装后可收回权限。
4. 首次安装后可选择「本地使用」或「连接服务器」。连接服务器时填写服务入口，例如 `https://notes.example.org`，不要加 `/api` 或 `/mcp`。在受信局域网或 VPN 下也可以使用私网 IP 和端口，HTTP 本身不加密。连接 NAS 时按系统提示允许局域网访问。用服务器账号登录，确认笔记和附件可用。

**先确认安装包类型。** 新测试包使用独立包名 `app.cloudnotes.desktop.testing` 和临时签名，与正式版分开安装。正式版沿用 `app.cloudnotes.desktop`。早期测试包使用正式包名和临时签名，升级前请导出本地保险库，验证恢复后再考虑卸载。卸载会清除本机应用数据。

## 触发及产物范围

[工作流](../.github/workflows/android-apk.yml)从 `main` 手动选择 **Run workflow** 和 `release`，通过 `android-release` 环境审批后生成正式包。推送到 `build/android-apk` 分支仅生成独立测试包。当前构建使用只读仓库权限，只上传验签通过的 APK 和校验文件。公开仓库的工作流产物可由有读取权限的登录用户下载。工作流不创建 Release，不上传签名密钥。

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
pnpm android:apk --mode release --targets aarch64  # 先按下文配置正式签名
```

项目会准备 Tauri 原生工程，安装应用图标和 Android Keystore 桥接，打包内置前端，并检查包名、网络权限、原生库、对齐和签名。输出目录为 `target/mobile/android/`。默认构建正式版，缺少升级校验配置时停止。`--mode debug` 仅用于临时测试，应用无需连接开发电脑。其他架构需先安装相应的 Rust 目标。命令行接受逗号分隔的 `aarch64,armv7,i686,x86_64` 子集。

## 使用长期密钥

长期使用前，请按照 [Android 应用签名指南](https://developer.android.com/studio/publish/app-signing)创建并离线备份专用 keystore。使用本机安全的凭据管理工具给当前进程提供以下环境变量。

| 变量 | 用途 |
| --- | --- |
| `ANDROID_KEYSTORE_PATH` | keystore 的绝对路径，保存在仓库之外 |
| `ANDROID_KEY_ALIAS` | 签名密钥的别名 |
| `ANDROID_KEYSTORE_PASSWORD` | 密钥库口令 |
| `ANDROID_KEY_PASSWORD` | 密钥口令，省略时沿用密钥库口令 |
| `ANDROID_SIGNER_SHA256` | 已安装正式包的签名证书 SHA-256 指纹 |
| `ANDROID_PREVIOUS_VERSION_CODE` | 上一个正式版本码 |

在仓库根目录运行 `pnpm android:apk --mode release --targets aarch64`。也可通过安全的环境注入 `ANDROID_KEYSTORE_BASE64` 替代路径，两者只能选一。不要把密钥和口令写入 Git、工作流文件或聊天消息。后续安装包应沿用原签名密钥，并递增版本号。

## 正式包覆盖升级

1. 在 GitHub 为 `android-release` 环境限制可部署分支为 `main`，配置人工审批。将上述签名材料以 Secrets 注入，使用 Base64 形式的 keystore。
2. 将正式签名证书的 SHA-256 指纹写入环境变量 `ANDROID_SIGNER_SHA256`，将上一正式包的版本码写入 `ANDROID_PREVIOUS_VERSION_CODE`（首次为 0）。应从可信的既有安装包或离线密钥库核对指纹。
3. 从 `main` 手动运行工作流，选择 `release`。工作流会在安装构建工具前一次列出所有缺失的签名配置名称。版本码留空时，取 Tauri 配置中的 `bundle.android.versionCode` 与上一正式版本码加一两者中的较大值。版本码必须大于上一正式包，必要时可在工作流中手动填写或在本地指定 `--version-code 2000`。构建时校验包名、证书和实际版本。正式发布后更新环境中的上一版本码。
4. 在测试机安装上一正式包，新建带附件的笔记并导出备份。使用 `adb install -r <新包路径>` 原地升级，重启后核对解锁、附件和同步状态。签名不符时应停止并核对密钥，避免卸载。

## 分享与速记

长按应用图标可打开「快速记录」，也可添加同名桌面组件。系统分享菜单接受单次分享的文字、网页地址或一个具有读取权限的文件（上限 8 MB）。解锁后确认目标工作区及服务器地址。文字进入收件箱，图片和其他文件会生成独立笔记。待分享内容仅在内存中排队，进程被终止后需要从原应用再次分享。
