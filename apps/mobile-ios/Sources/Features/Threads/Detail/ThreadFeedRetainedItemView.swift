import SwiftUI

private struct ThreadFeedAttachmentURLKey: EnvironmentKey {
    static let defaultValue: (@Sendable (String) -> URL?)? = nil
}

private struct ThreadFeedAttachmentURLLoaderKey: EnvironmentKey {
    static let defaultValue: (@Sendable (String) async throws -> URL)? = nil
}

private struct ThreadFeedAttachmentURLInvalidatorKey: EnvironmentKey {
    static let defaultValue: (@Sendable (String) -> Void)? = nil
}

public extension EnvironmentValues {
    /// Resolves a host attachment id to the URL that serves it, for HTML renders and MCP apps in the feed
    /// (RN `ThreadHtmlRender`, `ThreadMcpApp`). Nil until the core client can serve attachments.
    var threadFeedAttachmentURL: (@Sendable (String) -> URL?)? {
        get { self[ThreadFeedAttachmentURLKey.self] }
        set { self[ThreadFeedAttachmentURLKey.self] = newValue }
    }

    /// Asynchronously mints and fetches an authenticated capability URL (`create_asset_url` -> Pen HTTP loopback)
    /// for an `html.render` attachment when not yet cached synchronously in `threadFeedAttachmentURL`.
    var threadFeedAttachmentURLLoader: (@Sendable (String) async throws -> URL)? {
        get { self[ThreadFeedAttachmentURLLoaderKey.self] }
        set { self[ThreadFeedAttachmentURLLoaderKey.self] = newValue }
    }

    /// Clears a cached `html.render` attachment URL before retrying a failed load.
    var threadFeedAttachmentURLInvalidator: (@Sendable (String) -> Void)? {
        get { self[ThreadFeedAttachmentURLInvalidatorKey.self] }
        set { self[ThreadFeedAttachmentURLInvalidatorKey.self] = newValue }
    }
}

/// An HTML render, a sent message or an MCP app in the feed (RN `renderFeedEntry.tsx:115-224`).
/// A render or an app draws only when its attachment URL resolves; the item still holds its place in the turn.
struct ThreadFeedRetainedItemView: View {
    @Environment(\.threadFeedAttachmentURL) private var attachmentURL
    @Environment(\.threadFeedAttachmentURLLoader) private var attachmentURLLoader
    @Environment(\.threadFeedAttachmentURLInvalidator) private var attachmentURLInvalidator
    @Environment(\.threadMcpAppContext) private var mcpContext
    @Environment(\.openURL) private var openURL
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    let item: ThreadFeedRetainedItem

    var body: some View {
        switch item.content {
        case .sentMessage(let text):
            // RN `<View className="mb-1 px-1">` around the assistant markdown.
            ThreadMarkdownRendererView(markdown: text)
                .padding(.horizontal, 4)
                .padding(.bottom, 4)
                // RN draws a sent message with the assistant markdown, GenUI included (renderFeedEntry.tsx:132).
                .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
        case .htmlRender(let attachmentID, let title, let height):
            ThreadHtmlRenderRetainedCardView(
                slotID: item.id,
                attachmentID: attachmentID,
                title: title,
                minHeight: height.map { CGFloat($0) } ?? LiveHtmlSecurityPolicy.minContentHeight,
                syncResolver: attachmentURL,
                asyncLoader: attachmentURLLoader,
                invalidator: attachmentURLInvalidator,
                onOpenExternalURL: { url in openURL(url) }
            )
            .padding(.bottom, 4)
        case .mcpApp(_, _, let reference):
            #if canImport(WebKit)
            if let reference, let context = mcpContext {
                ThreadMcpAppView(client: context.client, viewModel: context.viewModel, environmentID: context.environmentID,
                                 reference: reference, itemID: item.id, openURL: { url in
                    await withCheckedContinuation { continuation in
                        openURL(url) { continuation.resume(returning: $0) }
                    }
                })
                .id("\(context.viewModel.loadTaskKey):\(reference.sourceThreadID):\(reference.itemID):\(reference.attachmentID)")
                .padding(.bottom, 8)
            }
            #endif
        }
    }
}

private struct ThreadHtmlRenderRetainedCardView: View {
    @Environment(\.goatPalette) private var palette
    let slotID: String
    let attachmentID: String
    let title: String
    let minHeight: CGFloat
    let syncResolver: (@Sendable (String) -> URL?)?
    let asyncLoader: (@Sendable (String) async throws -> URL)?
    let invalidator: (@Sendable (String) -> Void)?
    let onOpenExternalURL: (URL) -> Void

    @State private var resolvedURL: URL?
    @State private var loadError: String?
    @State private var isLoading = false
    @State private var reloadGeneration = 0

    private var effectiveURL: URL? {
        if let direct = syncResolver?(attachmentID) {
            return direct
        }
        return resolvedURL
    }

    var body: some View {
        Group {
            if let url = effectiveURL {
                LiveHtmlWebView(
                    sourceURL: url,
                    mode: .htmlRender,
                    title: title,
                    slotID: slotID,
                    minHeight: minHeight,
                    onOpenExternalURL: onOpenExternalURL
                )
            } else if asyncLoader != nil {
                if let loadError {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(title.isEmpty ? "HTML Render" : title)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        HStack(spacing: 10) {
                            Text(loadError)
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(2)
                            Spacer(minLength: 8)
                            Button("Retry") {
                                invalidator?(attachmentID)
                                resolvedURL = nil
                                self.loadError = nil
                                reloadGeneration += 1
                            }
                            .font(.caption.weight(.medium))
                            .buttonStyle(.bordered)
                        }
                        .padding(12)
                        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                    }
                } else {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(title.isEmpty ? "HTML Render" : title)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        ZStack {
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(palette.card.color)
                                .overlay(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                )
                            ProgressView()
                                .tint(palette.foregroundMuted.color)
                        }
                        .frame(maxWidth: .infinity)
                        .frame(height: max(minHeight, LiveHtmlSecurityPolicy.minContentHeight))
                    }
                }
            }
        }
        .task(id: "\(slotID):\(attachmentID):\(reloadGeneration)") {
            guard syncResolver?(attachmentID) == nil, let loader = asyncLoader else { return }
            isLoading = true
            loadError = nil
            defer { isLoading = false }
            do {
                let url = try await loader(attachmentID)
                guard !Task.isCancelled else { return }
                resolvedURL = url
            } catch {
                guard !Task.isCancelled else { return }
                loadError = GoatCoreError.userFacingMessage(
                    for: error,
                    fallback: "Could not load HTML render."
                )
            }
        }
    }
}
