import SwiftUI

enum SentMediaPresentation: Equatable {
    case gallery, pdf, audio, video, file, unknown

    @MainActor
    static func kind(_ attachment: ThreadMessageAttachment) -> Self {
        switch attachment.kind {
        case .image: return .gallery
        case .file:
            let mime = attachment.mimeType.lowercased().trimmingCharacters(in: .whitespaces)
            if mime.hasPrefix("audio/") { return .audio }
            if mime.hasPrefix("video/") { return .video }
            if ThreadMessageAttachmentsView.isPDF(attachment) { return .pdf }
            return .file
        case .unknown: return .unknown
        }
    }

    static func visible(_ items: [ThreadMessageAttachment], inline: Set<String>) -> [ThreadMessageAttachment] {
        items.filter { $0.kind == .image || !inline.contains($0.id) }
    }
}

struct SentMediaGallery: View {
    @Environment(\.locale) private var locale
    let thread: GoatThreadRef
    let items: [ThreadMessageAttachment]
    let loader: any SentAttachmentLoading
    @State var selected: String
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            TabView(selection: $selected) {
                ForEach(items) { item in
                    SentAttachmentContent(thread: thread, attachment: item, loader: loader)
                        .tag(item.id)
                }
            }
            #if os(iOS)
            .tabViewStyle(.page(indexDisplayMode: items.count > 1 ? .automatic : .never))
            #endif
            .navigationTitle(items.first { $0.id == selected }?.name ?? GoatL10n.sourceText("Attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.sourceText("Close", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { dismiss() }
                }
            }
        }
    }
}
