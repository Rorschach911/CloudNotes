# 四端本地构建

macOS、Windows、iOS 和 Android 共用同一套 Tauri 入口和前端。四端均可使用本机保险库或连接已部署的 [CloudNotes 容器](Docker.md)。在应用中填写容器的访问地址，无需重新打包。程序不在手机或电脑上启动一个多用户服务器。

在仓库根目录安装 Node.js 22、pnpm 10、Rust stable 和[对应平台的 Tauri 工具链](https://v2.tauri.app/start/prerequisites/)，然后运行以下命令。

```sh
pnpm install --frozen-lockfile
pnpm test
node --test apps/cloudnotes/src-tauri/mobile-bridges/native.test.mjs
```

## macOS 和 Windows

在相应系统上安装本机编译工具。macOS 需要 Xcode 命令行工具。Windows 需要 MSVC C++ 生成工具、Windows SDK、WebView2，以及编译内置 OpenSSL 所需的 Perl 和 NASM。项目构建使用工作区根目录的 target。

```sh
# Mac 本机临时签名，仅供本地使用。请勿设置用于公证的 Apple 账号环境变量。
pnpm tauri:build --ci --bundles app,dmg --config '{"bundle":{"macOS":{"signingIdentity":"-"}}}' -- --locked

# Windows 原生 PowerShell
pnpm tauri:build --ci --bundles nsis,msi -- --locked
```

安装包分别位于 `target/release/bundle/dmg`、`nsis` 和 `msi`。

### 签名发行与桌面更新

在 GitHub 创建仅允许 `main`、需审批的 `desktop-release` 环境。手动运行[桌面打包工作流](../.github/workflows/desktop-release.yml)即可生成 Windows x64 NSIS、macOS 通用 DMG 和更新清单。工作流只上传构建产物，发布由维护者控制。

两个平台分别预检。若日志显示 `Missing desktop-release settings`，在该环境补齐列出的变量和 Secrets 后重跑。预检只接收 Secret 是否已设置的标记，实际导入证书、签名和验签仍在后续步骤执行。

| 配置 | 内容 |
| --- | --- |
| 通用变量 | `CLOUDNOTES_UPDATE_BASE_URL` 为以斜杠结尾的 HTTPS 静态更新目录，`CLOUDNOTES_UPDATER_PUBLIC_KEY` 为 [Tauri 更新公钥](https://v2.tauri.app/plugin/updater/)内容 |
| 通用 Secrets | `TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`，单独离线备份 |
| Windows | 变量 `WINDOWS_CERTIFICATE_THUMBPRINT`，Secrets `WINDOWS_CERTIFICATE_BASE64`（PFX）、`WINDOWS_CERTIFICATE_PASSWORD` |
| macOS | 变量 `APPLE_SIGNING_IDENTITY`、`APPLE_TEAM_ID`，Secrets `APPLE_CERTIFICATE`（Base64 P12）、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_ID`、`APPLE_PASSWORD`（应用专用密码） |

构建正式版前，将 `tauri.conf.json` 的版本号提升到新的稳定版本（例如 `0.1.1`），并按所选更新源设置 `CLOUDNOTES_UPDATE_BASE_URL`。更新地址和公钥会写入客户端。

#### 用 GitHub Releases 托管更新

1. 本仓库填写 `https://github.com/Rorschach911/CloudNotes/releases/latest/download/`。使用其他公开仓库时替换所有者和仓库名，保留末尾斜杠。
2. 签名工作流通过后，在同一仓库创建正式发布草稿，标签为 `v` 加已签名版本号（例如 `v0.1.1`）。从两个平台的 Actions 产物中取出 `v0.1.1/` 下的安装包、更新包和 `.sig` 文件，以及根目录的 `windows-x86_64.json`、`darwin-aarch64.json`、`darwin-x86_64.json`，作为单独的发布附件上传。保持文件原名，无需上传目录或整个 Actions 压缩包。
3. 核对每份 JSON 中的版本与签名，确认下载地址指向该标签的 `releases/download/v0.1.1/<文件名>`，且文件名与实际附件一致。确认附件完整后再发布并标为最新正式版。客户端从 `releases/latest/download/` 获取清单，按清单中的固定版本地址下载安装包。首次发布完整清单前，更新入口尚不可用。

#### 用自有 HTTPS 目录托管更新

将两个平台的产物合并到同一静态目录，保留相对路径。先部署 `v0.1.1/` 下的文件，再上线根目录的三份 JSON。

已配置更新的客户端在「外观与存储」中可以检查新版、选择启动时自动检查。确认安装后，客户端会校验下载包签名和签名中绑定的版本，保存编辑器内容，再启动安装和重启。未签名构建不请求更新服务。

## Android

在 [Android 安装包指南](Android.md) 查看 Actions 下载、ARM64 构建、长期签名及覆盖升级的注意事项。已安装 SDK、NDK、JDK 并设置环境变量后，在项目根目录执行以下命令。

```sh
rustup target add aarch64-linux-android
pnpm android:test
pnpm android:apk --mode debug --targets aarch64
```

安装包和校验文件输出到 `target/mobile/android/`。构建脚本自动调用 `native.mjs` 准备 Android Keystore 桥接和图标。测试包每次签名不同，首次正式使用前应配置长期密钥，妥善备份本机数据。要在 Android Studio 中调试，可先运行 `node apps/cloudnotes/src-tauri/mobile-bridges/native.mjs android init`。

## iOS

需要完整 Xcode、iOS 17 或更高版本的 SDK、XcodeGen 和 Tauri 所需的原生构建工具。构建脚本会基于 Tauri 生成的 `gen/apple/project.yml` 重新生成 Xcode 项目，请先把手改的工程配置转入持久的配置文件。在 Apple Silicon Mac 上先验证模拟器。

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
node apps/cloudnotes/src-tauri/mobile-bridges/native.mjs ios init
pnpm --filter @cloudnotes/app tauri ios dev --open
```

在 Xcode 中选择模拟器运行。热更新模式下，WebView 加载开发服务器。分享收件箱只允许应用内置页面读取，需要用构建后的应用验证。

### iOS 签名、分发和覆盖升级

1. 在首次初始化前确定应用标识。当前主应用是 `app.cloudnotes.desktop`，两个扩展为 `app.cloudnotes.desktop.share` 和 `app.cloudnotes.desktop.widget`。若需使用自己的标识，请修改 `tauri.conf.json` 的 `identifier`，以下扩展后缀和共享组将自动派生。已分发应用需保留原有主应用标识。
2. 在 Apple Developer 同一开发团队下注册三个 App ID，创建 `group.app.cloudnotes.desktop` 并为三者启用同一个 [App Group](https://developer.apple.com/documentation/xcode/configuring-app-groups)。该组应仅授予本应用和这两个扩展。登录 Xcode 开发者账号，确认证书、设备和三个目标各自的描述文件有效。使用自动签名时，Xcode 需要对应团队的权限。
3. 把下列示例团队号改为实际值。在仓库根目录执行脚本。每次发包递增构建号。开发包和限定设备测试包可通过 Xcode 的 Devices and Simulators 在已注册设备上安装。

```sh
export APPLE_DEVELOPMENT_TEAM=ABCDE12345
node scripts/ios-release.mjs debugging 1
node scripts/ios-release.mjs release-testing 2
node scripts/ios-release.mjs app-store-connect 3
```

4. 脚本使用 [Tauri iOS 导出方式](https://v2.tauri.app/reference/cli/#ios-build)，只接受本轮新生成且主程序、两个扩展均通过签名、团队、共享组、包名、版本核验的 IPA。输出位于 `target/mobile/ios/`。先在测试机安装旧包，保存一条笔记，退出后直接安装同标识的新包并检查笔记、解锁与分享功能。
5. 脚本不会上传应用。完成真机验收后，用 Transporter 上传 `app-store-connect` 包至对应 App Store Connect 应用，等处理完成后在 TestFlight 选择构建和测试组，用测试账户验证覆盖更新，再按需要提交审核。

### iOS 分享与主屏速记

在 iOS 14 及以上的系统分享菜单中选 CloudNotes，可暂存一段文字、一个 HTTP(S) 网页链接、单张图片或单个文件。文件上限 8 MiB，文字上限 65,536 个 UTF-16 单元，队列最多 8 项。系统暂存区使用 iOS 完整数据保护、排除系统备份，尚未写入加密笔记库。分享扩展不访问网络。请在 24 小时内打开 CloudNotes 并解锁，核对本机或服务器、工作区和内容后确认保存。取消会丢弃该项，已过期项目会在下次读取收件箱或暂存时清理。

iOS 17 及以上可在主屏幕添加「CloudNotes 快速记录」[交互小组件](https://developer.apple.com/documentation/widgetkit/adding-interactivity-to-widgets-and-live-activities)，点击按钮后解锁并输入内容。小组件只传递打开指令，不显示笔记。真机测试应覆盖冷启动和后台返回、锁屏后解锁、从 Safari 与照片和文件应用分享、取消、超限拒绝以及离线重试。

iOS 和 macOS 的 Info.plist 含[局域网访问用途说明](https://developer.apple.com/documentation/bundleresources/information-property-list/nslocalnetworkusagedescription)。如果系统询问是否允许访问本地网络，请根据要连接的服务器选择授权。移动工程保存在本机 gen 目录中，勿将签名材料提交到仓库。

## 真机验收

1. 用临时账户创建本地保险库，写一条测试笔记，彻底退出应用。重新进入后使用 PIN 解锁，确认笔记仍在。再测试修改 PIN 和主动锁定。
2. 切到服务器，输入局域网 IP 或 HTTPS 域名和端口，用服务器测试账号登录，确认图片验证码、二次认证和笔记读写正常。另一台设备用相同账号登录并核对内容。
3. 断开网络，检查连接错误提示。切回本地并解锁，确认两端笔记互不混入。切换另一台服务器时检查登录状态隔离。
4. 测试附件、图片、下载、前后台切换及系统权限拒绝。模拟器无法覆盖真机钥匙串、硬件安全模块和系统网络提示的所有行为。
