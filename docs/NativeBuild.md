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

## Android

在 [Android 安装包指南](Android.md) 查看 Actions 下载、ARM64 构建、长期签名及覆盖升级的注意事项。已安装 SDK、NDK、JDK 并设置环境变量后，在项目根目录执行以下命令。

```sh
rustup target add aarch64-linux-android
pnpm android:test
pnpm android:apk --mode debug --targets aarch64
```

安装包和校验文件输出到 `target/mobile/android/`。构建脚本自动调用 `native.mjs` 准备 Android Keystore 桥接和图标。测试包每次签名不同，首次正式使用前应配置长期密钥，妥善备份本机数据。要在 Android Studio 中调试，可先运行 `node apps/cloudnotes/src-tauri/mobile-bridges/native.mjs android init`。

## iOS

需要完整 Xcode、iOS SDK 和 Tauri 所需的原生构建工具。在 Apple Silicon Mac 上先验证模拟器。

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
node apps/cloudnotes/src-tauri/mobile-bridges/native.mjs ios init
pnpm --filter @cloudnotes/app tauri ios dev --open
```

在 Xcode 中选择模拟器运行。真机需选择自己的开发团队和可用的 Bundle ID，再按本地签名配置构建。标识变更应在首次初始化前完成。以下命令生成开发测试包。

```sh
node apps/cloudnotes/src-tauri/mobile-bridges/native.mjs ios build --target aarch64 --export-method debugging
```

iOS 和 macOS 的 Info.plist 含[局域网访问用途说明](https://developer.apple.com/documentation/bundleresources/information-property-list/nslocalnetworkusagedescription)。如果系统询问是否允许访问本地网络，请根据要连接的服务器选择授权。移动工程保存在本机 gen 目录中，勿将签名材料提交到仓库。

## 真机验收

1. 用临时账户创建本地保险库，写一条测试笔记，彻底退出应用。重新进入后使用原主密码解锁，确认笔记仍在。再测试 PIN 和主动锁定。
2. 切到服务器，输入局域网 IP 或 HTTPS 域名和端口，用服务器测试账号登录，确认图片验证码、二次认证和笔记读写正常。另一台设备用相同账号登录并核对内容。
3. 断开网络，检查连接错误提示。切回本地并解锁，确认两端笔记互不混入。切换另一台服务器时检查登录状态隔离。
4. 测试附件、图片、下载、前后台切换及系统权限拒绝。模拟器无法覆盖真机钥匙串、硬件安全模块和系统网络提示的所有行为。
