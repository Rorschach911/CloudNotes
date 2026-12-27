import Foundation

/// Only this short-lived inbox is shared. No vault credentials enter the extensions.
enum ShareInbox {
    static let limit = 8 * 1024 * 1024
    static let protection: Data.WritingOptions = [.atomic, .completeFileProtection]
    static let attributes: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.complete]

    static func folder() throws -> URL {
        let manager = FileManager.default
        guard let group = Bundle.main.object(forInfoDictionaryKey: "CNShareGroup") as? String,
              let base = manager.containerURL(forSecurityApplicationGroupIdentifier: group) else {
            throw CocoaError(.fileWriteNoPermission)
        }
        var inbox = base.appendingPathComponent("CloudNotesShare", isDirectory: true)
        try manager.createDirectory(at: inbox, withIntermediateDirectories: true, attributes: attributes)
        var flags = URLResourceValues()
        flags.isExcludedFromBackup = true
        try inbox.setResourceValues(flags)
        return inbox
    }

    static func enqueue(text: String, file: URL? = nil, name: String? = nil, mime: String? = nil) throws {
        let manager = FileManager.default
        let inbox = try folder()
        let entries = try manager.contentsOfDirectory(at: inbox, includingPropertiesForKeys: [.contentModificationDateKey])
        var count = 0
        for entry in entries {
            let name = entry.lastPathComponent
            let partial = name.hasPrefix(".partial-")
            guard UUID(uuidString: partial ? String(name.dropFirst(9)) : name) != nil else { continue }
            let date = try entry.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
            if let date = date, date.timeIntervalSinceNow < -86400 {
                try manager.removeItem(at: entry)
            } else if !partial {
                count += 1
            }
        }
        guard count < 8, text.utf16.count <= 65536, file != nil || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw CocoaError(.fileWriteOutOfSpace)
        }
        let id = UUID().uuidString
        let temp = inbox.appendingPathComponent(".partial-" + id, isDirectory: true)
        try manager.createDirectory(at: temp, withIntermediateDirectories: false, attributes: attributes)
        defer { try? manager.removeItem(at: temp) }
        var offer = ["text": text]
        if let file = file {
            guard file.isFileURL, try file.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else {
                throw CocoaError(.fileReadNoPermission)
            }
            let input = try FileHandle(forReadingFrom: file)
            defer { try? input.close() }
            var data = Data()
            while let part = try input.read(upToCount: 65536), !part.isEmpty {
                guard data.count + part.count <= limit else { throw CocoaError(.fileReadTooLarge) }
                data.append(part)
            }
            offer["name"] = String((name ?? file.lastPathComponent).prefix(240))
            offer["mime"] = mime ?? "application/octet-stream"
            try data.write(to: temp.appendingPathComponent("data"), options: protection)
        }
        try JSONSerialization.data(withJSONObject: offer)
            .write(to: temp.appendingPathComponent("offer.json"), options: protection)
        try manager.moveItem(at: temp, to: inbox.appendingPathComponent(id, isDirectory: true))
    }
}
