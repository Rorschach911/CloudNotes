import AppIntents
import SwiftUI
import WidgetKit

private struct Entry: TimelineEntry { let date = Date() }
private struct Provider: TimelineProvider {
    func placeholder(in context: Context) -> Entry { Entry() }
    func getSnapshot(in context: Context, completion: @escaping (Entry) -> Void) { completion(Entry()) }
    func getTimeline(in context: Context, completion: @escaping (Timeline<Entry>) -> Void) {
        completion(Timeline(entries: [Entry()], policy: .never))
    }
}

@main
struct CaptureWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "CloudNotesCapture", provider: Provider()) { _ in
            Button(intent: QuickCaptureIntent()) {
                VStack(spacing: 10) {
                    Image(systemName: "square.and.pencil").font(.largeTitle)
                    Text("快速记录").font(.headline)
                }
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .containerBackground(for: .widget) { Color(red: 0.09, green: 0.19, blue: 0.46) }
        }
        .configurationDisplayName("CloudNotes 快速记录")
        .description("打开速记并选择保存位置。")
        .supportedFamilies([.systemSmall])
        .contentMarginsDisabled()
    }
}
