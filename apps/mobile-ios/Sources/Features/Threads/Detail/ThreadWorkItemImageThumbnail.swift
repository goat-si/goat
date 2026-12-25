import SwiftUI

enum ThreadWorkItemImageDecoder {
    /// A thumbnail is at most 240pt tall, so no screenshot needs more pixels on its long side.
    static let maxPixelDimension = 1200

    /// Decodes off the main thread through `GoatImageCache`.
    static func decode(_ data: Data, key: String? = nil) async -> GoatCachedImage? {
        await GoatImageCache.shared.decode(data: data, key: key, maxPixelDimension: maxPixelDimension)
    }
}

/// One tool image at a fixed height: a kept screenshot, bytes from the output, or a workspace file.
struct WorkItemImageThumbnail: View {
    @Environment(\.locale) private var environmentLocale
    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    @Environment(\.goatPalette) private var palette
    @Environment(\.threadWorkspaceMediaLoader) private var workspaceLoader
    @Environment(\.sentAttachmentConnection) private var connection
    let image: ThreadToolImage
    let loader: (any SentAttachmentLoading)?
    let threadRef: GoatThreadRef?
    let height: CGFloat
    @State private var model = SentAttachmentImageModel()
    @State private var decoded: (id: String, image: GoatCachedImage)?
    @State private var workspaceFile: URL?
    @State private var failedID: String?
    @State private var retryNonce = 0
    @State private var reloads = SentAttachmentReloads()
    /// The last load of a workspace file failed because of the connection.
    @State private var lostConnection = false

    /// What starts a load. The loaders come and go with the connection: a thumbnail drawn without one loads once it is there.
    private struct LoadKey: Hashable {
        let imageID: String
        let retry: Int
        let isUnavailable: Bool
        let connection: String?
    }

    /// Stable across row reuse, so a scrolled-back thumbnail draws from memory at once.
    private var cacheKey: String {
        "tool-image|\(threadRef?.environmentId ?? "")|\(threadRef?.threadId ?? "")|\(image.id)"
    }

    private var isSVG: Bool {
        if case .workspace(let path) = image { return ThreadMediaKind.fileExtension(path) == "svg" }
        return false
    }

    private var unavailable: Bool {
        if case .attachment = image, loader == nil || threadRef == nil { return true }
        if case .workspace = image, workspaceLoader == nil { return true }
        return false
    }

    var body: some View {
        Group {
            if isSVG, let workspaceFile {
                ThreadSafeSVGImage(url: workspaceFile)
                    .frame(width: height * 1.35)
                    .allowsHitTesting(false)
            } else if let hit = (decoded?.id == image.id ? decoded?.image : nil) ?? GoatImageCache.shared.cachedImage(forKey: cacheKey) {
                hit.swiftUIImage.resizable().scaledToFit()
            } else if unavailable {
                placeholder(GoatL10n.sourceText("Unavailable", locale: locale), showRetry: false)
            } else if failedID == image.id {
                placeholder(GoatL10n.sourceText("Unavailable", locale: locale), showRetry: true)
            } else {
                placeholder(nil, showRetry: false)
            }
        }
        .frame(height: height)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .task(id: LoadKey(imageID: image.id, retry: retryNonce, isUnavailable: unavailable, connection: connection)) { await load() }
    }

    private func load() async {
        // What is drawn stays when only the connection changed.
        if decoded?.id == image.id { return }
        let hasFailed = failedID == image.id
        failedID = nil
        if !isSVG, GoatImageCache.shared.cachedImage(forKey: cacheKey) != nil { return }
        let result: GoatCachedImage?
        switch image {
        case .inline(_, _, let data):
            result = await ThreadWorkItemImageDecoder.decode(data, key: cacheKey)
        case .attachment(let ref):
            guard let loader, let threadRef else { return }
            await model.follow(loader: loader, thread: threadRef, attachment: ThreadMessageAttachment(
                id: ref.attachmentID, kind: .image, name: "screen.png", mimeType: ref.mimeType, sizeBytes: ref.byteLen ?? 0
            ), connection: connection, retry: retryNonce)
            guard case .loaded(let data) = model.state else {
                if case .failed = model.state { failedID = image.id }
                return
            }
            result = await ThreadWorkItemImageDecoder.decode(data, key: cacheKey)
        case .workspace(let path):
            guard let workspaceLoader else { return }
            guard reloads.admits(connection: connection, retry: retryNonce, hasFailed: hasFailed && !lostConnection) else {
                failedID = image.id
                return
            }
            lostConnection = false
            do {
                let url = try await workspaceLoader(path)
                if isSVG {
                    workspaceFile = url
                    return
                }
                result = await GoatImageCache.shared.load(
                    url: url, key: cacheKey, maxPixelDimension: ThreadWorkItemImageDecoder.maxPixelDimension
                )
            } catch {
                if !Task.isCancelled {
                    lostConnection = SentAttachmentReloads.isAboutTheConnection(error)
                    failedID = image.id
                }
                return
            }
        }
        guard !Task.isCancelled else { return }
        if let result {
            decoded = (image.id, result)
        } else {
            failedID = image.id
        }
    }

    private func placeholder(_ text: String?, showRetry: Bool) -> some View {
        ZStack {
            palette.groupedCard.color
            if let text {
                VStack(spacing: 4) {
                    Text(text).font(.caption2).foregroundStyle(palette.foregroundMuted.color)
                    if showRetry {
                        Button(GoatL10n.sourceText("Retry", locale: locale)) { retryNonce += 1 }
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .buttonStyle(.plain)
                    }
                }
            } else {
                ProgressView().controlSize(.mini)
            }
        }
        .frame(minWidth: height * 1.35)
    }
}
