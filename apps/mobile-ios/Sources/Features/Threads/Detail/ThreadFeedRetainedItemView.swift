import SwiftUI

private struct ThreadFeedAttachmentURLKey: EnvironmentKey {
    static let defaultValue: (@Sendable (String) -> URL?)? = nil
}

public extension EnvironmentValues {
    /// Resolves a host attachment id to the URL that serves it, for HTML renders and MCP apps in the feed
    /// (RN `ThreadHtmlRender`, `ThreadMcpApp`). Nil until the core client can serve attachments.
    var threadFeedAttachmentURL: (@Sendable (String) -> URL?)? {
        get { self[ThreadFeedAttachmentURLKey.self] }
        set { self[ThreadFeedAttachmentURLKey.self] = newValue }
    }
}

/// An HTML render, a sent message or an MCP app in the feed (RN `renderFeedEntry.tsx:115-224`).
/// A render or an app draws only when its attachment URL resolves; the item still holds its place in the turn.
struct ThreadFeedRetainedItemView: View {
    @Environment(\.threadFeedAttachmentURL) private var attachmentURL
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
            if let url = attachmentURL?(attachmentID) {
                LiveHtmlWebView(
                    sourceURL: url, mode: .htmlRender, title: title, slotID: item.id,
                    minHeight: height.map { CGFloat($0) } ?? LiveHtmlSecurityPolicy.minContentHeight
                )
                .padding(.bottom, 4)
            }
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
