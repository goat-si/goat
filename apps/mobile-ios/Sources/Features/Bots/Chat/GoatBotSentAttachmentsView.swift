import SwiftUI

extension GoatBotFullViewModel {
    /// The open chat as a thread, for reading its attachments from the machine that holds it.
    var chatThreadRef: GoatThreadRef? {
        guard let chatID, let machineID = bot?.machineID, !machineID.isEmpty else { return nil }
        return GoatThreadRef(environmentId: machineID, threadId: chatID)
    }

    /// Reads images and videos the bot names by path from the chat's machine, as the thread feed does.
    var workspaceMediaLoader: (@MainActor @Sendable (String) async throws -> URL)? {
        guard let chatThreadRef, let client = liveVoiceClient as? any GoatCoreClientProtocol else { return nil }
        let threadID = HostScopedThreadID.format(environmentID: chatThreadRef.environmentId, threadID: chatThreadRef.threadId)
        return ThreadFeedNavigation.workspaceMediaLoader(client: client, threadID: threadID)
    }

    /// Reads files from the chat's computer. Nil while this phone cannot or may not.
    var hostAttachmentLoader: (any SentAttachmentLoading)? {
        chatThreadRef.flatMap { thread in
            (liveVoiceClient as? any GoatCoreClientProtocol).flatMap { SentAttachmentAccess.loader($0, for: thread) }
        }
    }

    var sentAttachmentLoader: (any SentAttachmentLoading)? {
        let host = hostAttachmentLoader
        let picked = sentAttachmentsByKey.values.joined()
        guard !picked.isEmpty else { return host }
        return GoatBotSentAttachmentLoader(picked: Dictionary(picked.map { ($0.id, $0.localURI) }, uniquingKeysWith: { first, _ in first }), host: host ?? (sentAttachmentHostOffline ? OfflineAttachmentLoader() : nil))
    }

    var sentAttachmentHostOffline: Bool {
        guard let chatThreadRef, let client = liveVoiceClient as? any GoatCoreClientProtocol else { return false }
        return SentAttachmentAccess.isOffline(client, for: chatThreadRef)
    }

    /// Mints the page's address on the machine that made it, reusing one that has not expired.
    func loadHtmlRender(_ attachmentID: String, cache: ThreadFeedAttachmentURLCache = .shared) async throws -> GoatMcpAppAssetURL {
        guard let chatThreadRef, let client = liveVoiceClient as? any GoatCoreMcpAppClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "mcpAppAssetURL")
        }
        let scope = ThreadFeedAttachmentCacheScope(environmentID: chatThreadRef.environmentId, threadID: chatThreadRef.threadId)
        if let cached = cache.validAsset(scope: scope, attachmentID: attachmentID) { return cached }
        let asset = try await client.mcpAppAssetURL(
            threadID: chatThreadRef.threadId, environmentID: chatThreadRef.environmentId, attachmentID: attachmentID
        )
        cache.store(scope: scope, attachmentID: attachmentID, url: asset.url, expiresAt: asset.expiresAt)
        return asset
    }

    func forgetHtmlRender(_ attachmentID: String, cache: ThreadFeedAttachmentURLCache = .shared) {
        guard let chatThreadRef else { return }
        cache.invalidate(
            scope: ThreadFeedAttachmentCacheScope(environmentID: chatThreadRef.environmentId, threadID: chatThreadRef.threadId),
            attachmentID: attachmentID
        )
    }
}

/// Shared with threads (`Core/Media/SentAttachmentOnPhone.swift`).
typealias GoatBotSentAttachmentLoader = PhoneFirstAttachmentLoader

/// The photos, videos and files of a sent message (RN GoatBotUserAttachments.tsx), drawn and opened as the thread feed's.
struct GoatBotSentAttachmentsView: View {
    /// RN draws a sent video 220pt wide and photos narrower, so a photo never fills the chat.
    static let maxWidth: CGFloat = 220
    let viewModel: GoatBotFullViewModel
    let attachments: [ThreadMessageAttachment]
    /// Not on the host yet, so a file has no page there to open.
    var isOnPhone = false

    var body: some View {
        let view = ThreadMessageAttachmentsView(attachments: attachments, threadRef: viewModel.chatThreadRef)
            .environment(\.sentAttachmentLoader, viewModel.sentAttachmentLoader)
            .environment(\.sentAttachmentHostOffline, viewModel.sentAttachmentHostOffline)
            .environment(\.sentAttachmentConnection, viewModel.attachmentConnection)
        if isOnPhone { view.environment(nil as GoatNavigator?) } else { view }
    }
}

/// A page the bot made with `html.render`, in the chat at full width (RN GoatBotHtmlRender.tsx). It is the live HTML card,
/// so a prompt from the page is sent only right after the person taps it.
struct GoatBotHtmlRenderRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    @Environment(\.liveHtmlSendPrompt) private var sendPrompt
    let viewModel: GoatBotFullViewModel
    let rowID: String
    let page: GoatBotHtmlRenderRef
    @State private var state = ThreadHtmlRenderCardState()
    @State private var attempt = 0

    private var identity: ThreadHtmlRenderCardState.Identity {
        ThreadHtmlRenderCardState.Identity(
            scope: viewModel.chatThreadRef.map { ThreadFeedAttachmentCacheScope(environmentID: $0.environmentId, threadID: $0.threadId) },
            slotID: rowID, attachmentID: page.attachmentID
        )
    }

    private struct LoadKey: Hashable {
        let identity: ThreadHtmlRenderCardState.Identity
        let attempt: Int
    }

    private var minHeight: CGFloat {
        LiveHtmlSecurityPolicy.clampContentHeight(page.height.map { CGFloat($0) } ?? LiveHtmlSecurityPolicy.minContentHeight)
    }

    var body: some View {
        let copy = GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        Group {
            if let url = state.effectiveURL(identity: identity, syncURL: nil) {
                LiveHtmlWebView(
                    sourceURL: url,
                    mode: .htmlRender,
                    title: page.title,
                    slotID: "goat-bot:\(rowID)",
                    minHeight: minHeight,
                    onOpenExternalURL: { openURL($0) },
                    onSendPrompt: ThreadFencedBlockView.promptHandler(sendPrompt)
                )
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    Text(page.title)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                    if let error = state.errorMessage(for: identity) {
                        Text(error)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                        GoatBotActionChip(label: copy.tryAgain) {
                            viewModel.forgetHtmlRender(page.attachmentID)
                            state.prepareRetry(identity: identity)
                            attempt += 1
                        }
                    } else {
                        ProgressView()
                            .tint(palette.foregroundMuted.color)
                            .frame(maxWidth: .infinity, minHeight: minHeight)
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .goatBotHomeCard(palette)
            }
        }
        .task(id: LoadKey(identity: identity, attempt: attempt)) {
            let loading = identity
            state.syncIdentity(loading)
            guard state.effectiveURL(identity: loading, syncURL: nil) == nil else { return }
            state.beginLoad(identity: loading)
            do {
                let asset = try await viewModel.loadHtmlRender(page.attachmentID)
                guard !Task.isCancelled else { return }
                state.recordSuccess(identity: loading, asset: asset)
            } catch {
                guard !Task.isCancelled else { return }
                state.recordFailure(identity: loading, message: GoatCoreError.userFacingMessage(for: error, fallback: copy.pageFailed))
            }
        }
    }
}
