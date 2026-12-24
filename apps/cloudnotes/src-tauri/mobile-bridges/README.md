# CloudNotes Mobile Native Security Bridges (Android & iOS)

This directory contains the platform-native security bridge implementations specified in **DESIGN-03 §5.4**:

- **Android (`android/CloudNotesSecurityPlugin.kt`)**:
  - `WindowManager.LayoutParams.FLAG_SECURE` enabled by default (blanks app-switcher snapshots and blocks screenshots/screen recording, toggleable via `policy.android_flag_secure`).
  - `BiometricPrompt` bound to Android Keystore (`AES-256-GCM`, `AUTH_BIOMETRIC_STRONG`).
  - `ProcessLifecycleOwner` `Lifecycle.ON_STOP` background grace-period timer emitting `backgroundLockTriggered`.
- **iOS (`ios/CloudNotesSecurityPlugin.swift`)**:
  - Instant fullscreen `UIVisualEffectView` Gaussian blur + Lock Shield logo installed in `UIApplication.willResignActiveNotification` so iOS App Switcher snapshots never capture note contents.
  - `UIApplication.didEnterBackgroundNotification` grace-period auto-lock trigger (`backgroundLockTriggered`).
  - `LAContext` Face ID / Touch ID biometric verification.

## Static Build Integration Steps

When building mobile binaries on a host with Android NDK / Xcode installed:

### Android (Requires Android SDK + NDK + JDK 17)
1. Initialize the Tauri Android project:
   ```bash
   pnpm --filter @cloudnotes/app tauri android init
   ```
2. Copy `android/CloudNotesSecurityPlugin.kt` into:
   `apps/cloudnotes/src-tauri/gen/android/app/src/main/java/app/cloudnotes/mobile/security/CloudNotesSecurityPlugin.kt`
3. Add dependencies to `gen/android/app/build.gradle.kts`:
   ```kotlin
   implementation("androidx.biometric:biometric:1.1.0")
   implementation("androidx.lifecycle:lifecycle-process:2.8.7")
   ```
4. Register `CloudNotesSecurityPlugin` in your Tauri plugin manifest and wire the `backgroundLockTriggered` listener to invoke `lock_client(false)`.
5. Build APK/AAB:
   ```bash
   pnpm --filter @cloudnotes/app tauri android build
   ```

### iOS (Requires macOS + Xcode 15+)
1. Initialize the Tauri iOS project:
   ```bash
   pnpm --filter @cloudnotes/app tauri ios init
   ```
2. Add `ios/CloudNotesSecurityPlugin.swift` to the generated Xcode project (`gen/apple/Sources/`).
3. Add `NSFaceIDUsageDescription` to `gen/apple/cloudnotes_iOS/Info.plist`:
   ```xml
   <key>NSFaceIDUsageDescription</key>
   <string>使用 Face ID 快速解锁你的加密 CloudNotes 笔记库</string>
   ```
4. Link `LocalAuthentication.framework` and register the Swift plugin entry symbol `init_plugin_cloudnotes_security`.
5. Build IPA:
   ```bash
   pnpm --filter @cloudnotes/app tauri ios build
   ```
