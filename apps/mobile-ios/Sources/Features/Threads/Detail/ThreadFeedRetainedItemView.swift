import SwiftUI

private struct ThreadFeedAttachmentURLKey: EnvironmentKey {
    static let defaultValue: (@Sendable (String) -> URL?)? = nil
}

private struct ThreadFeedAttachmentURLLoaderKey: EnvironmentKey {
    static let defaultValue: (@Sendable (String) async throws -> GoatMcpAppAssetURL)? = nil
}

private struct ThreadFeedAttachmentURLInvalidatorKey: EnvironmentKey {
    static let defaultValue: (@Sendable (String) -> Void)? = nil
}

private struct ThreadFeedAttachmentScopeKey: EnvironmentKey {
    static let defaultValue: ThreadFeedAttachmentCacheScope? = nil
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
    var threadFeedAttachmentURLLoader: (@Sendable (String) async throws -> GoatMcpAppAssetURL)? {
        get { self[ThreadFeedAttachmentURLLoaderKey.self] }
        set { self[ThreadFeedAttachmentURLLoaderKey.self] = newValue }
    }

    /// Clears a cached `html.render` attachment URL before retrying a failed load.
    var threadFeedAttachmentURLInvalidator: (@Sendable (String) -> Void)? {
        get { self[ThreadFeedAttachmentURLInvalidatorKey.self] }
        set { self[ThreadFeedAttachmentURLInvalidatorKey.self] = newValue }
    }

    /// Thread & machine scope for `html.render` attachment loading so view recycling never leaks prior thread URLs.
    var threadFeedAttachmentScope: ThreadFeedAttachmentCacheScope? {
        get { self[ThreadFeedAttachmentScopeKey.self] }
        set { self[ThreadFeedAttachmentScopeKey.self] = newValue }
    }
}

/// Pure, identity-fenced, expiry-aware state machine for `ThreadHtmlRenderRetainedCardView`.
struct ThreadHtmlRenderCardState: Equatable {
    struct Identity: Hashable, Equatable {
        let scope: ThreadFeedAttachmentCacheScope?
        let slotID: String
        let attachmentID: String
    }

    struct LoadedAsset: Equatable {
        let identity: Identity
        let url: URL
        let expiresAt: Date
    }

    struct Failure: Equatable {
        let identity: Identity
        let message: String
    }

    private(set) var loaded: LoadedAsset?
    private(set) var failure: Failure?

    func effectiveURL(identity: Identity, syncURL: URL?, now: Date = Date()) -> URL? {
        if let syncURL, LiveHtmlSecurityPolicy.isValidAssetSourceURL(syncURL) {
            return syncURL
        }
        if let loaded,
           loaded.identity == identity,
           loaded.expiresAt.timeIntervalSince1970 > now.timeIntervalSince1970 + ThreadFeedAttachmentURLCache.expirySafetyMargin,
           LiveHtmlSecurityPolicy.isValidAssetSourceURL(loaded.url) {
            return loaded.url
        }
        return nil
    }

    func errorMessage(for identity: Identity) -> String? {
        guard let failure, failure.identity == identity else { return nil }
        return failure.message
    }

    mutating func syncIdentity(_ identity: Identity, now: Date = Date()) {
        if let loaded,
           loaded.identity != identity || loaded.expiresAt.timeIntervalSince1970 <= now.timeIntervalSince1970 + ThreadFeedAttachmentURLCache.expirySafetyMargin {
            self.loaded = nil
        }
        if let failure, failure.identity != identity {
            self.failure = nil
        }
    }

    mutating func beginLoad(identity: Identity) {
        if loaded?.identity != identity {
            loaded = nil
        }
        failure = nil
    }

    mutating func recordSuccess(identity: Identity, asset: GoatMcpAppAssetURL) {
        guard LiveHtmlSecurityPolicy.isValidAssetSourceURL(asset.url) else {
            loaded = nil
            failure = Failure(identity: identity, message: "Host returned an unsafe HTML render asset URL.")
            return
        }
        loaded = LoadedAsset(identity: identity, url: asset.url, expiresAt: asset.expiresAt)
        failure = nil
    }

    mutating func recordFailure(identity: Identity, message: String) {
        if loaded?.identity == identity {
            loaded = nil
        }
        failure = Failure(identity: identity, message: message)
    }

    mutating func prepareRetry(identity: Identity) {
        loaded = nil
        failure = nil
    }
}

/// An HTML render, a sent message or an MCP app in the feed (RN `renderFeedEntry.tsx:115-224`).
/// A render or an app draws only when its attachment URL resolves; the item still holds its place in the turn.
struct ThreadFeedRetainedItemView: View {
    @Environment(\.threadFeedAttachmentURL) private var attachmentURL
    @Environment(\.threadFeedAttachmentURLLoader) private var attachmentURLLoader
    @Environment(\.threadFeedAttachmentURLInvalidator) private var attachmentURLInvalidator
    @Environment(\.threadFeedAttachmentScope) private var attachmentScope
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
                scope: attachmentScope,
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
        case .mediaGen(let media):
            ThreadMediaGenFeedItemView(media: media)
        }
    }
}

private struct ThreadHtmlRenderRetainedCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    let scope: ThreadFeedAttachmentCacheScope?
    let slotID: String
    let attachmentID: String
    let title: String
    let minHeight: CGFloat
    let syncResolver: (@Sendable (String) -> URL?)?
    let asyncLoader: (@Sendable (String) async throws -> GoatMcpAppAssetURL)?
    let invalidator: (@Sendable (String) -> Void)?
    let onOpenExternalURL: (URL) -> Void

    @State private var cardState = ThreadHtmlRenderCardState()
    @State private var reloadGeneration = 0

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    private var shownTitle: String { title.isEmpty ? GoatL10n.sourceText("HTML Render", locale: locale) : title }

    private var identity: ThreadHtmlRenderCardState.Identity {
        ThreadHtmlRenderCardState.Identity(scope: scope, slotID: slotID, attachmentID: attachmentID)
    }

    private var taskKey: TaskKey {
        TaskKey(identity: identity, reloadGeneration: reloadGeneration)
    }

    private struct TaskKey: Hashable {
        let identity: ThreadHtmlRenderCardState.Identity
        let reloadGeneration: Int
    }

    var body: some View {
        let currentIdentity = identity
        let syncURL = syncResolver?(attachmentID)
        let effectiveURL = cardState.effectiveURL(identity: currentIdentity, syncURL: syncURL)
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
                if let loadError = cardState.errorMessage(for: currentIdentity) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(shownTitle)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        HStack(spacing: 10) {
                            Text(loadError)
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(2)
                            Spacer(minLength: 8)
                            Button(GoatL10n.sourceText("Retry", locale: locale)) {
                                invalidator?(attachmentID)
                                cardState.prepareRetry(identity: currentIdentity)
                                reloadGeneration &+= 1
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
                        Text(shownTitle)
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
        .onChange(of: currentIdentity) { _, nextIdentity in
            cardState.syncIdentity(nextIdentity)
        }
        .onAppear {
            let now = Date()
            let hadLoaded = cardState.loaded != nil
            cardState.syncIdentity(currentIdentity, now: now)
            if hadLoaded && cardState.loaded == nil,
               cardState.effectiveURL(identity: currentIdentity, syncURL: syncResolver?(attachmentID), now: now) == nil,
               asyncLoader != nil {
                reloadGeneration &+= 1
            }
        }
        .task(id: taskKey) {
            let activeIdentity = currentIdentity
            cardState.syncIdentity(activeIdentity)
            guard cardState.effectiveURL(identity: activeIdentity, syncURL: syncResolver?(attachmentID)) == nil,
                  let loader = asyncLoader else { return }
            cardState.beginLoad(identity: activeIdentity)
            do {
                let asset = try await loader(attachmentID)
                guard !Task.isCancelled else { return }
                cardState.recordSuccess(identity: activeIdentity, asset: asset)
            } catch {
                guard !Task.isCancelled else { return }
                cardState.recordFailure(
                    identity: activeIdentity,
                    message: GoatCoreError.userFacingMessage(
                        for: error,
                        fallback: "Could not load HTML render."
                    )
                )
            }
        }
    }
}
