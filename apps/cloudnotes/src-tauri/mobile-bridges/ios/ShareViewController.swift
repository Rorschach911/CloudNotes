import UIKit
import UniformTypeIdentifiers

final class ShareViewController: UIViewController {
    private let status = UILabel()
    private let action = UIButton(type: .system)
    private let cancel = UIButton(type: .system)
    private var saved = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        status.numberOfLines = 0
        status.textAlignment = .center
        status.text = "暂存到 CloudNotes\n\n支持一段文字、一个网页链接或一个 8 MB 以内的文件。请在 24 小时内打开应用，解锁并确认保存到指定工作区。"
        action.setTitle("暂存", for: .normal)
        action.addTarget(self, action: #selector(submit), for: .touchUpInside)
        cancel.setTitle("取消", for: .normal)
        cancel.addTarget(self, action: #selector(dismissShare), for: .touchUpInside)
        let stack = UIStackView(arrangedSubviews: [status, action, cancel])
        stack.axis = .vertical
        stack.spacing = 18
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerYAnchor.constraint(equalTo: view.safeAreaLayoutGuide.centerYAnchor),
            stack.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor, constant: -16)
        ])
    }

    @objc private func dismissShare() {
        extensionContext?.cancelRequest(withError: CocoaError(.userCancelled))
    }

    private func finish(_ success: Bool) {
        saved = success
        if success {
            status.text = "已暂存到此设备。请打开 CloudNotes 确认保存。"
            action.setTitle("完成", for: .normal)
            cancel.isHidden = true
        } else {
            status.text = "暂存失败。请检查文件权限、大小和设备存储，或先在 CloudNotes 处理待保存内容。最多暂存 8 项，每次限一个文件或一段文字。"
            action.setTitle("重试", for: .normal)
        }
        action.isEnabled = true
        cancel.isEnabled = true
    }

    @objc private func submit() {
        if saved {
            extensionContext?.completeRequest(returningItems: nil, completionHandler: nil)
            return
        }
        let items = (extensionContext?.inputItems as? [NSExtensionItem] ?? []).flatMap { $0.attachments ?? [] }
        guard items.count == 1, let provider = items.first else { finish(false); return }
        action.isEnabled = false
        cancel.isEnabled = false
        let complete: (Bool) -> Void = { [weak self] success in
            DispatchQueue.main.async { self?.finish(success) }
        }
        let types = provider.registeredTypeIdentifiers.compactMap { UTType($0) }
        if types.contains(.url), !types.contains(.fileURL) {
            provider.loadObject(ofClass: NSURL.self) { value, _ in
                guard let url = value as? URL, let scheme = url.scheme?.lowercased(),
                      ["http", "https"].contains(scheme), url.host != nil,
                      url.user == nil, url.password == nil else { complete(false); return }
                do { try ShareInbox.enqueue(text: url.absoluteString); complete(true) }
                catch { complete(false) }
            }
        } else if types.contains(where: { $0.conforms(to: .plainText) }), !types.contains(.fileURL) {
            provider.loadObject(ofClass: NSString.self) { value, _ in
                guard let text = value as? String else { complete(false); return }
                do { try ShareInbox.enqueue(text: text); complete(true) }
                catch { complete(false) }
            }
        } else if let type = types.first(where: { $0.conforms(to: .data) && !$0.conforms(to: .url) }) {
            // The temporary file is valid only for the duration of this callback.
            let name = provider.suggestedName
            provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { file, _ in
                guard let file = file else { complete(false); return }
                do {
                    try ShareInbox.enqueue(text: "", file: file, name: name, mime: type.preferredMIMEType)
                    complete(true)
                } catch { complete(false) }
            }
        } else if types.contains(.fileURL) {
            provider.loadObject(ofClass: NSURL.self) { value, _ in
                guard let file = value as? URL, file.isFileURL, file.startAccessingSecurityScopedResource() else {
                    complete(false); return
                }
                defer { file.stopAccessingSecurityScopedResource() }
                do {
                    let mime = UTType(filenameExtension: file.pathExtension)?.preferredMIMEType
                    try ShareInbox.enqueue(text: "", file: file, mime: mime)
                    complete(true)
                } catch { complete(false) }
            }
        } else {
            complete(false)
        }
    }
}
