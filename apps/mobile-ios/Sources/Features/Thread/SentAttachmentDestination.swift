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
                SentAttachmentContent(thread: thread, attachment: attachment, loader: loader)
            } else if failed {
                Button("Retry") { retry += 1 }
            } else {
                ProgressView("Loading attachment")
            }
        }
        .navigationTitle(attachment?.name ?? "Attachment")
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

    static func find(_ id: String, in messages: [ThreadMessageItem]) -> ThreadMessageAttachment? {
        messages.lazy.flatMap(\.attachments).first { $0.id == id }
    }
}

struct SentAttachmentContent: View {
    let thread: GoatThreadRef
    let attachment: ThreadMessageAttachment
    let loader: any SentAttachmentLoading
    @State private var model = SentAttachmentImageModel()
    @State private var retry = 0

    var body: some View {
        Group {
            switch model.state {
            case .idle, .loading: ProgressView("Loading attachment")
            case .failed: failure
            case .loaded(let data):
                if attachment.kind == .image {
                    SentAttachmentDecodedImageView(data: data, failureView: { failure })
                } else if ThreadMessageAttachmentsView.isPDF(attachment) {
                    SentAttachmentAsyncPDFView(data: data, failureView: { failure })
                } else if let text = String(data: data, encoding: .utf8), !text.contains("\0") {
                    ScrollView { Text(text).textSelection(.enabled).padding() }
                } else {
                    ContentUnavailableView("No preview for this file", systemImage: "doc", description: Text(attachment.name))
                }
            }
        }
        .task(id: retry) { await model.load(loader: loader, thread: thread, attachment: attachment) }
    }

    private var failure: some View {
        VStack {
            Text("Could not open attachment")
            Button("Retry") { retry += 1 }
        }
    }
}

private struct SentAttachmentDecodedImageView<Failure: View>: View {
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
                resolved.swiftUIImage
                    .resizable()
                    .scaledToFit()
            } else if failedKey == key || !GoatImageCache.hasValidImageHeader(in: data) {
                failureView()
            } else {
                ProgressView("Loading attachment")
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
                ProgressView("Loading attachment")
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
