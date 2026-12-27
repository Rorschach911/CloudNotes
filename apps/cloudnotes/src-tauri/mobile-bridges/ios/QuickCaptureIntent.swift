import AppIntents
import Foundation

@available(iOS 17.0, *)
struct QuickCaptureIntent: AppIntent {
    static var title: LocalizedStringResource = "CloudNotes 快速记录"
    static var openAppWhenRun: Bool = true

    func perform() async throws -> some IntentResult {
        // Coalesce taps while the user unlocks the app. Never accept note text here.
        try Data().write(to: ShareInbox.folder().appendingPathComponent("quick"), options: ShareInbox.protection)
        return .result()
    }
}
