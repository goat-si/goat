import SwiftUI
import PDFKit
import AVKit

@MainActor
enum SentAttachmentDestination {
    static func register(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        guard supportsAttachments(workspace.client) else { return }
        registry.registerPartial(.threadAttachment) { [weak workspace] route in
            guard let workspace, case .threadAttachment(let thread, let id) = route,
                  let loader = SentAttachmentAccess.loader(workspace.client, for: thread) else { return nil }
            let detail = workspace.detailViewModel(for: thread.threadId, machineID: thread.environmentId)
            return AnyView(SentAttachmentScreen(thread: thread, id: id, detail: detail, loader: loader))
        }
    }

    private static func supportsAttachments(_ client: any GoatCoreClientProtocol) -> Bool {
        if let gate = client as? CutoverGatedGoatCoreClient { return supportsAttachments(gate.underlying) }
        return client is any SentAttachmentLoading || client is DeferredLiveGoatCoreClient
    }
}

/// Resolve metadata only within the selected thread, including when opened from a link.
struct SentAttachmentScreen: View {
    @Environment(\.locale) private var locale
    let thread: GoatThreadRef
    let id: String
    let detail: ThreadDetailViewModel
    let loader: any SentAttachmentLoading
    @State private var attachment: ThreadMessageAttachment?
    @State private var failed = false
    @State private var retry = 0

    var body: some View {
        Group {
            if let attachment {
                SentAttachmentContent(thread: thread, attachment: attachment, loader: loader, composer: detail)
            } else if failed {
                Button(GoatL10n.sourceText("Retry", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { retry += 1 }
            } else {
                ProgressView(GoatL10n.sourceText("Loading attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .navigationTitle(attachment?.name ?? GoatL10n.sourceText("Attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        .task(id: retry) {
            failed = false
            if let existing = Self.find(id, in: detail.messages) {
                attachment = existing
                return
            }
            do {
                let loaded = try await detail.client.loadThreadDetail(threadID: thread.threadId, machineID: thread.environmentId)
                try Task.checkCancellation()
                attachment = Self.find(id, in: loaded.messages)
                failed = attachment == nil
            } catch {
                if !Task.isCancelled { failed = true }
            }
        }
    }

    /// The file whose card was tapped. An older message may not be among those the thread has loaded.
    static var opened: ThreadMessageAttachment?

    static func find(_ id: String, in messages: [ThreadMessageItem]) -> ThreadMessageAttachment? {
        if let opened, opened.id == id { return opened }
        return messages.lazy.flatMap(\.attachments).first { $0.id == id }
    }
}

struct SentAttachmentContent: View {
    @Environment(\.sentAttachmentConnection) private var connection
    @Environment(\.locale) private var locale
    let thread: GoatThreadRef
    let attachment: ThreadMessageAttachment
    let loader: any SentAttachmentLoading
    /// The thread whose composer takes files from here. The media gallery passes none and keeps its own toolbar.
    var composer: ThreadDetailViewModel?
    @State private var model = SentAttachmentImageModel()
    @State private var retry = 0

    var body: some View {
        Group {
            switch model.state {
            case .idle, .loading: ProgressView(GoatL10n.sourceText("Loading attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            case .failed: failure
            case .loaded(let data):
                if attachment.kind == .image {
                    SentAttachmentDecodedImageView(data: data, failureView: { failure })
                        .modifier(SentAttachmentShare(name: attachment.name, data: composer == nil ? nil : data))
                } else if ThreadMessageAttachmentsView.isPDF(attachment) {
                    SentAttachmentAsyncPDFView(data: data, failureView: { failure })
                        .modifier(SentAttachmentShare(name: attachment.name, data: composer == nil ? nil : data))
                } else if AttachmentDocument.isZip(name: attachment.name, mimeType: attachment.mimeType) {
                    ZipArchiveView(name: attachment.name, subtitle: subtitle, source: .data(data), actions: actions)
                } else {
                    AttachmentDocumentViewer(
                        name: attachment.name, mimeType: attachment.mimeType, subtitle: subtitle,
                        source: .data(data), sizeBytes: data.count
                    )
                }
            }
        }
        .task(id: [connection ?? "", "\(retry)"]) {
            await model.follow(loader: loader, thread: thread, attachment: attachment, connection: connection, retry: retry)
        }
    }

    private var subtitle: String {
        attachment.sizeBytes > 0 ? AttachmentViewerL10n.size(attachment.sizeBytes) : ""
    }

    private var actions: AttachmentDocumentActions {
        guard let composer else { return AttachmentDocumentActions() }
        return AttachmentDocumentActions(addToChat: { name, _, data in await Self.add(data, name: name, to: composer) })
    }

    /// Stages a file in the thread's composer through its own limits. Returns the composer's reason when it refuses.
    static func add(_ data: Data, name: String, to composer: ThreadDetailViewModel) async -> String? {
        do {
            let file = try await Task.detached(priority: .userInitiated) { try SentAttachmentFile(data: data, name: name) }.value
            let before = composer.stagedAttachments.count
            await composer.stageImportedFileURLsAsync([file.url])
            guard composer.stagedAttachments.count > before else {
                return composer.sendErrorMessage ?? AttachmentViewerL10n.pick("Please try again.", "다시 시도하세요.")
            }
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    private var failure: some View {
        VStack {
            Text(GoatL10n.sourceText("Could not open attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            Button(GoatL10n.sourceText("Retry", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { retry += 1 }
        }
    }
}

/// Save or share for images and PDFs, which draw in their own views.
private struct SentAttachmentShare: ViewModifier {
    let name: String
    let data: Data?
    @State private var file: SentAttachmentFile?
    @State private var alert: UserVisibleAlert?

    func body(content: Content) -> some View {
        if let data {
            content
                .toolbar {
                    ToolbarItem(placement: .primaryAction) {
                        Button(AttachmentViewerL10n.pick("Save or share", "저장 또는 공유"), systemImage: "square.and.arrow.up") {
                            do { file = try SentAttachmentFile(data: data, name: name) } catch {
                                alert = UserVisibleAlert(
                                    title: AttachmentViewerL10n.pick("Could not save file", "파일을 저장할 수 없음"),
                                    message: error.localizedDescription
                                )
                            }
                        }
                    }
                }
                .attachmentShareSheet($file)
                .attachmentAlert($alert)
        } else {
            content
        }
    }
}

private struct SentAttachmentDecodedImageView<Failure: View>: View {
    @Environment(\.locale) private var locale
    let data: Data
    @ViewBuilder let failureView: () -> Failure

    @State private var decoded: GoatCachedImage?
    @State private var decodedKey: String?
    @State private var failedKey: String?

    var body: some View {
        let key = GoatImageCache.dataCacheKey(for: data, maxPixelDimension: nil)
        let resolved = (decodedKey == key ? decoded : nil)
            ?? GoatImageCache.shared.cachedImage(forKey: key)
        Group {
            if let resolved {
                // Pinch, double tap and pan while zoomed; at 1x a drag stays with the navigation stack's swipe back.
                ThreadZoomableContent {
                    resolved.swiftUIImage
                        .resizable()
                        .scaledToFit()
                }
            } else if failedKey == key || !GoatImageCache.hasValidImageHeader(in: data) {
                failureView()
            } else {
                ProgressView(GoatL10n.sourceText("Loading attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .task(id: key) {
            if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                decodedKey = key
                decoded = hit
                failedKey = nil
                return
            }
            guard GoatImageCache.hasValidImageHeader(in: data) else {
                failedKey = key
                return
            }
            let result = await GoatImageCache.shared.decode(data: data, key: key, maxPixelDimension: nil)
            guard !Task.isCancelled else { return }
            if let result {
                decodedKey = key
                decoded = result
                failedKey = nil
            } else {
                failedKey = key
            }
        }
    }
}

private final class SendablePDFBox: @unchecked Sendable {
    let document: PDFDocument
    init(_ document: PDFDocument) { self.document = document }
}

private struct SentAttachmentAsyncPDFView<Failure: View>: View {
    @Environment(\.locale) private var locale
    let data: Data
    @ViewBuilder let failureView: () -> Failure

    @State private var document: PDFDocument?
    @State private var parsedCount: Int?
    @State private var failed = false

    var body: some View {
        Group {
            if let document, parsedCount == data.count {
                SentPDF(document: document)
            } else if failed {
                failureView()
            } else {
                ProgressView(GoatL10n.sourceText("Loading attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .task(id: data.count) {
            failed = false
            let bytes = data
            let parsed = await Task.detached(priority: .userInitiated) { () -> SendablePDFBox? in
                guard let doc = PDFDocument(data: bytes) else { return nil }
                return SendablePDFBox(doc)
            }.value
            guard !Task.isCancelled else { return }
            if let parsed {
                document = parsed.document
                parsedCount = bytes.count
            } else {
                failed = true
            }
        }
    }
}

#if canImport(UIKit)
private struct SentPDF: UIViewRepresentable {
    let document: PDFDocument
    func makeUIView(context: Context) -> PDFView {
        let view = PDFView()
        view.autoScales = true
        view.document = document
        return view
    }
    func updateUIView(_ view: PDFView, context: Context) {}
}
#else
private struct SentPDF: NSViewRepresentable {
    let document: PDFDocument
    func makeNSView(context: Context) -> PDFView {
        let view = PDFView()
        view.autoScales = true
        view.document = document
        return view
    }
    func updateNSView(_ view: PDFView, context: Context) {}
}
#endif
