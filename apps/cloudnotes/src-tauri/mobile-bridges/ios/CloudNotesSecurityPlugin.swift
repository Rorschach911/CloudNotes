import Foundation
import LocalAuthentication
import UIKit
import Tauri

private struct BackgroundGraceArgs: Decodable {
    let graceSeconds: TimeInterval
}

private struct BiometricArgs: Decodable {
    let reason: String?
}

/// CloudNotes iOS Native Security Bridge (DESIGN-03 §5.4).
///
/// Implements:
/// 1. Instant fullscreen `UIVisualEffectView` Gaussian blur + Lock Logo overlay in `willResignActive`
///    so iOS App Switcher snapshots NEVER capture sensitive note content.
/// 2. `didEnterBackground` grace-period timer emitting `backgroundLockTriggered` to Rust/JS.
/// 3. `LAContext` Face ID / Touch ID hardware biometric authentication.
final class CloudNotesSecurityPlugin: Plugin {
    private var privacyOverlay: UIVisualEffectView?
    private var backgroundGraceSeconds: TimeInterval = 30
    private var backgroundEnteredAt: Date?
    private var lockTimer: Timer?

    override func load(webview: WKWebView) {
        super.load(webview: webview)
        let nc = NotificationCenter.default
        nc.addObserver(
            self,
            selector: #selector(handleWillResignActive),
            name: UIApplication.willResignActiveNotification,
            object: nil
        )
        nc.addObserver(
            self,
            selector: #selector(handleDidBecomeActive),
            name: UIApplication.didBecomeActiveNotification,
            object: nil
        )
        nc.addObserver(
            self,
            selector: #selector(handleDidEnterBackground),
            name: UIApplication.didEnterBackgroundNotification,
            object: nil
        )
        nc.addObserver(
            self,
            selector: #selector(handleWillEnterForeground),
            name: UIApplication.willEnterForegroundNotification,
            object: nil
        )
    }

    deinit {
        NotificationCenter.default.removeObserver(self)
        lockTimer?.invalidate()
    }

    @objc public func setBackgroundGraceSeconds(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(BackgroundGraceArgs.self)
        backgroundGraceSeconds = max(0, args.graceSeconds)
        invoke.resolve()
    }

    @objc public func isBiometricAvailable(_ invoke: Invoke) {
        let context = LAContext()
        var error: NSError?
        let available = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
        let biometryType: String
        switch context.biometryType {
        case .faceID: biometryType = "face_id"
        case .touchID: biometryType = "touch_id"
        default: biometryType = "none"
        }
        invoke.resolve([
            "available": available,
            "biometryType": biometryType,
        ])
    }

    @objc public func authenticateBiometric(_ invoke: Invoke) {
        let args = try? invoke.parseArgs(BiometricArgs.self)
        let reason = args?.reason ?? "验证 Face ID / Touch ID 以解锁 CloudNotes 加密笔记库"
        let context = LAContext()
        context.localizedFallbackTitle = "使用 PIN / 主密码"

        var authError: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &authError) else {
            invoke.resolve([
                "verified": false,
                "message": authError?.localizedDescription ?? "生物识别不可用",
            ])
            return
        }

        context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: reason) { success, err in
            DispatchQueue.main.async {
                invoke.resolve([
                    "verified": success,
                    "message": err?.localizedDescription ?? "",
                ])
            }
        }
    }

    @objc private func handleWillResignActive() {
        DispatchQueue.main.async { [weak self] in
            self?.installPrivacyBlurOverlay()
        }
    }

    @objc private func handleDidBecomeActive() {
        DispatchQueue.main.async { [weak self] in
            self?.removePrivacyBlurOverlay()
        }
    }

    @objc private func handleDidEnterBackground() {
        backgroundEnteredAt = Date()
        lockTimer?.invalidate()
        if backgroundGraceSeconds == 0 {
            emitBackgroundLock()
        } else {
            lockTimer = Timer.scheduledTimer(withTimeInterval: backgroundGraceSeconds, repeats: false) { [weak self] _ in
                self?.emitBackgroundLock()
            }
        }
    }

    @objc private func handleWillEnterForeground() {
        lockTimer?.invalidate()
        lockTimer = nil
        if let entered = backgroundEnteredAt, Date().timeIntervalSince(entered) >= backgroundGraceSeconds {
            emitBackgroundLock()
        }
        backgroundEnteredAt = nil
    }

    private func emitBackgroundLock() {
        trigger("backgroundLockTriggered", data: [
            "reason": "ios_background_grace_expired",
        ])
    }

    private func installPrivacyBlurOverlay() {
        guard privacyOverlay == nil, let window = activeKeyWindow() else { return }

        let blur = UIBlurEffect(style: .systemChromeMaterial)
        let effectView = UIVisualEffectView(effect: blur)
        effectView.frame = window.bounds
        effectView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        effectView.tag = 982_734

        let stack = UIStackView()
        stack.axis = .vertical
        stack.alignment = .center
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false

        let icon = UIImageView(image: UIImage(systemName: "lock.shield.fill"))
        icon.tintColor = .label
        icon.contentMode = .scaleAspectFit
        icon.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            icon.widthAnchor.constraint(equalToConstant: 56),
            icon.heightAnchor.constraint(equalToConstant: 56),
        ])

        let label = UILabel()
        label.text = "CloudNotes 已保护"
        label.font = .systemFont(ofSize: 18, weight: .semibold)
        label.textColor = .label

        stack.addArrangedSubview(icon)
        stack.addArrangedSubview(label)
        effectView.contentView.addSubview(stack)

        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: effectView.contentView.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: effectView.contentView.centerYAnchor),
        ])

        window.addSubview(effectView)
        privacyOverlay = effectView
    }

    private func removePrivacyBlurOverlay() {
        privacyOverlay?.removeFromSuperview()
        privacyOverlay = nil
    }

    private func activeKeyWindow() -> UIWindow? {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap { $0.windows }
            .first { $0.isKeyWindow }
    }
}

@_cdecl("init_plugin_cloudnotes_security")
func initPlugin() -> Plugin {
    return CloudNotesSecurityPlugin()
}
