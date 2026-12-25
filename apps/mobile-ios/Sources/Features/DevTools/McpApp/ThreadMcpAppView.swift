import SwiftUI

#if canImport(WebKit)
struct ThreadMcpAppView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var scheme
    @Environment(\.threadMcpAppFeed) private var feed
    @Environment(\.threadMcpAppFeedGeneration) private var feedGeneration
    @Environment(\.threadMcpAppContext) private var feedContext
    @Environment(\.locale) private var locale
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @ObservedObject private var pool = LiveHtmlWebViewPoolCoordinator.shared
    #if canImport(UIKit)
    @Environment(\.threadMcpAppAlerts) private var alerts
    #endif
    @StateObject private var runtime: ThreadMcpAppRuntime
    /// This view copy's claim on its pool slot.
    @State private var poolHolder = UUID()
    let reference: GoatMcpAppReference
    private let slotID: String
    private let viewModel: ThreadDetailViewModel
    private let environmentID: String?
    private let itemID: String

    init(client: any GoatCoreMcpAppClient, viewModel: ThreadDetailViewModel, environmentID: String?,
         reference: GoatMcpAppReference, itemID: String, openURL: @escaping @MainActor (URL) async -> Bool) {
        self.reference = reference
        self.viewModel = viewModel; self.environmentID = environmentID; self.itemID = itemID
        let slot = "mcp:\(viewModel.loadTaskKey):\(itemID):\(reference.attachmentID)"
        self.slotID = slot
        _runtime = StateObject(wrappedValue: ThreadMcpAppRuntime(client: client, viewModel: viewModel, environmentID: environmentID,
            reference: reference, slotID: slot, openURL: openURL))
    }

    /// Only the thread's feed supplies `threadMcpAppContext`, so a copy without it is the one on the full-screen route.
    private var isFullscreen: Bool { feedContext == nil && navigator != nil }
    /// The full-screen copy never gives its web view up to the feed's pool (RN `lruActive`, McpAppWebView.tsx:257).
    private var isActive: Bool { isFullscreen || pool.isActive(slotID: slotID) }

    private var fullscreenRoute: GoatRoute? {
        ThreadMcpAppScreen.route(environmentID: viewModel.machineID ?? environmentID, threadID: viewModel.threadID, itemID: itemID)
    }

    private var isRoutePresented: Bool {
        guard let fullscreenRoute, let navigator else { return false }
        return navigator.presentations.contains { $0.root == fullscreenRoute }
    }

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        if isFullscreen {
            app
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .modifier(AIDataConsentPrompt(scope: viewModel.aiDataAppScope))
                // A request for the person must not wait behind the app (RN McpAppFullscreenScreen.tsx).
                .onChange(of: ThreadMcpAppScreen.needsPerson(viewModel)) { _, needed in
                    if needed { runtime.screen?.close() }
                }
        } else {
            VStack(alignment: .leading, spacing: 4) {
                if let fullscreenRoute, navigator?.canOpen(fullscreenRoute.name) == true { header }
                app.frame(height: runtime.height)
            }
            .onChange(of: isRoutePresented, initial: true) { _, presented in
                if presented {
                    runtime.routeOpened()
                } else {
                    Task {
                        await runtime.returnFromFullscreen(isActive: pool.isActive(slotID: slotID), isPresented: isRoutePresented)
                    }
                }
            }
        }
    }

    /// The same row as a live visual's: what it is, and a round button that opens it (LiveHtmlWebView headerBar).
    private var header: some View {
        HStack(spacing: 8) {
            Text(reference.server)
                .font(.system(size: 12, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            Button {
                Task { await runtime.openFullscreen() }
            } label: {
                Image(systemName: "arrow.up.left.and.arrow.down.right")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .background(palette.card.color, in: Circle())
                    .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            }
            .buttonStyle(.plain)
            .disabled(runtime.isShownFullscreen || ThreadMcpAppScreen.needsPerson(viewModel))
            .accessibilityLabel(GoatL10n.string(forKey: "mcp_app_open_fullscreen", defaultValue: "Open full screen", locale: language))
            .accessibilityIdentifier("mcp-app-open-fullscreen")
        }
    }

    /// Tells the runtime where it is drawn. The navigator is only known once the view is on screen.
    private func placeRuntime() {
        runtime.displayMode = isFullscreen ? .fullscreen : .inline
        guard let navigator, let fullscreenRoute, navigator.canOpen(fullscreenRoute.name) else { return runtime.screen = nil }
        runtime.screen = ThreadMcpAppScreen(navigator: navigator, route: fullscreenRoute, viewModel: viewModel)
    }

    private func updateContext(_ size: CGSize) {
        placeRuntime()
        runtime.updateContext(palette: palette, dark: scheme == .dark, width: size.width, height: size.height)
    }

    private var app: some View {
        GeometryReader { geometry in
            Group {
                if runtime.isShownFullscreen {
                    palette.card.color.clipShape(RoundedRectangle(cornerRadius: 12))
                } else if !isActive {
                    ThreadMcpAppPausedCard(server: reference.server) { pool.acquire(slotID: slotID, holder: poolHolder) }
                } else { switch runtime.status {
                case .loading:
                    Color.clear
                case .ready:
                    if let coordinator = runtime.coordinator {
                        // One view per document; the container also swaps in place if SwiftUI keeps this view.
                        ThreadMcpAppWebView(coordinator: coordinator)
                            .id(ObjectIdentifier(coordinator))
                            .accessibilityLabel(GoatL10n.sourceText("\(reference.server) app", locale: language))
                            .overlay {
                                if !runtime.loaded { ProgressView().allowsHitTesting(false) }
                            }
                    }
                case .closed:
                    ThreadMcpAppClosedCard(server: reference.server) { reload() }
                case .navigated:
                    ThreadMcpAppPlaceholder(message: GoatL10n.sourceText("The \(reference.server) app left its page and was stopped", locale: language), reload: { reload() })
                case .failed:
                    ThreadMcpAppPlaceholder(message: GoatL10n.sourceText("Unable to load the \(reference.server) app", locale: language), reload: { reload() })
                } }
            }
            .onAppear { updateContext(geometry.size) }
            .onChange(of: geometry.size.width) { _, _ in updateContext(geometry.size) }
            .onChange(of: geometry.size.height) { _, _ in if isFullscreen { updateContext(geometry.size) } }
            .onChange(of: palette) { _, _ in updateContext(geometry.size) }
            .onChange(of: scheme) { _, _ in updateContext(geometry.size) }
        }
        .onAppear {
            if !isFullscreen { pool.acquire(slotID: slotID, holder: poolHolder) }
        }
        .onScrollVisibilityChange(threshold: 0.01) { visible in
            if !isFullscreen { pool.reportVisibility(slotID: slotID, holder: poolHolder, isVisible: visible) }
        }
        .task(id: isActive) {
            placeRuntime()
            #if canImport(UIKit)
            runtime.confirmationPresenter = alerts
            #endif
            if isActive { await runtime.start() } else { runtime.stop() }
        }
        .onChange(of: reference) { _, next in Task { await runtime.refresh(reference: next) } }
        .onChange(of: feed) { _, _ in Task { await runtime.refresh(reference: reference) } }
        .onChange(of: feedGeneration) { _, _ in Task { await runtime.refresh(reference: reference) } }
        .onDisappear {
            runtime.stop()
            guard !isFullscreen else { return }
            pool.reportVisibility(slotID: slotID, holder: poolHolder, isVisible: false)
            pool.release(slotID: slotID, holder: poolHolder)
        }
        #if !canImport(UIKit)
        .sheet(item: $runtime.confirmation, onDismiss: { runtime.sheetDismissed() }) { confirmation in
            ThreadMcpAppConfirmationView(confirmation: confirmation, answer: runtime.answer)
        }
        #endif
    }

    private func reload() {
        if !isFullscreen { pool.acquire(slotID: slotID, holder: poolHolder) }
        Task { await runtime.reload() }
    }
}

struct ThreadMcpAppPausedCard: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    let server: String
    let restore: () -> Void
    var body: some View {
        Button(action: restore) {
            VStack(spacing: 8) {
                Text(server).font(.subheadline.weight(.medium)).foregroundStyle(palette.foreground.color)
                Text(GoatL10n.sourceText("Tap or scroll to restore app", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.border.color))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText("Restore \(server) app", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }
}

struct ThreadMcpAppClosedCard: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    let server: String
    let reopen: () -> Void
    var body: some View {
        VStack(spacing: 8) {
            Text(GoatL10n.sourceText("The \(server) app was closed", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            Button(GoatL10n.sourceText("Show app", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), action: reopen).buttonStyle(.bordered)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.border.color))
    }
}

struct ThreadMcpAppPlaceholder: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    let message: String
    let reload: (() -> Void)?
    var body: some View {
        VStack(spacing: 8) {
            Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            if let reload { Button(GoatL10n.sourceText("Reload", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), action: reload) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.card.color)
    }
}

struct ThreadMcpAppConfirmationView: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    let confirmation: ThreadMcpAppConfirmation
    /// Records the choice and closes the sheet; the app hears it when the sheet has gone.
    let answer: (Bool) -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(confirmation.title).font(.headline).foregroundStyle(palette.foreground.color)
            if staticRendering {
                detail.frame(maxHeight: .infinity, alignment: .top)
            } else {
                ScrollView { detail }
            }
            HStack {
                Button(GoatL10n.sourceText("Cancel", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { answer(false) }
                Spacer()
                Button(confirmation.action) { answer(true) }
                    .buttonStyle(.borderedProminent).tint(palette.primary.color)
            }
        }
        .padding()
        .background(palette.sheet.color)
    }

    private var detail: some View {
        Text(confirmation.detail).textSelection(.enabled)
            .foregroundStyle(palette.foreground.color).frame(maxWidth: .infinity, alignment: .leading)
    }
}
#endif
