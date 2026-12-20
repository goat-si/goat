import SwiftUI

#if canImport(WebKit)
struct ThreadMcpAppView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var scheme
    @Environment(\.threadMcpAppFeed) private var feed
    @Environment(\.threadMcpAppFeedGeneration) private var feedGeneration
    @ObservedObject private var pool = LiveHtmlWebViewPoolCoordinator.shared
    #if canImport(UIKit)
    @Environment(\.threadMcpAppAlerts) private var alerts
    #endif
    @StateObject private var runtime: ThreadMcpAppRuntime
    /// This view copy's claim on its pool slot.
    @State private var poolHolder = UUID()
    let reference: GoatMcpAppReference
    private let slotID: String

    init(client: any GoatCoreMcpAppClient, viewModel: ThreadDetailViewModel, environmentID: String?,
         reference: GoatMcpAppReference, itemID: String, openURL: @escaping @MainActor (URL) async -> Bool) {
        self.reference = reference
        let slot = "mcp:\(viewModel.loadTaskKey):\(itemID):\(reference.attachmentID)"
        self.slotID = slot
        _runtime = StateObject(wrappedValue: ThreadMcpAppRuntime(client: client, viewModel: viewModel, environmentID: environmentID,
            reference: reference, slotID: slot, openURL: openURL))
    }

    var body: some View {
        GeometryReader { geometry in
            Group {
                if !pool.isActive(slotID: slotID) {
                    ThreadMcpAppPausedCard(server: reference.server) { pool.acquire(slotID: slotID, holder: poolHolder) }
                } else { switch runtime.status {
                case .loading:
                    Color.clear
                case .ready:
                    if let coordinator = runtime.coordinator {
                        // One view per document; the container also swaps in place if SwiftUI keeps this view.
                        ThreadMcpAppWebView(coordinator: coordinator)
                            .id(ObjectIdentifier(coordinator))
                            .accessibilityLabel("\(reference.server) app")
                            .overlay {
                                if !runtime.loaded { ProgressView().allowsHitTesting(false) }
                            }
                    }
                case .closed:
                    ThreadMcpAppClosedCard(server: reference.server) { reload() }
                case .navigated:
                    ThreadMcpAppPlaceholder(message: "The \(reference.server) app left its page and was stopped", reload: { reload() })
                case .failed(let message):
                    ThreadMcpAppPlaceholder(message: message, reload: { reload() })
                } }
            }
            .onAppear { runtime.updateContext(palette: palette, dark: scheme == .dark, width: geometry.size.width) }
            .onChange(of: geometry.size.width) { _, width in runtime.updateContext(palette: palette, dark: scheme == .dark, width: width) }
            .onChange(of: palette) { _, palette in runtime.updateContext(palette: palette, dark: scheme == .dark, width: geometry.size.width) }
            .onChange(of: scheme) { _, scheme in runtime.updateContext(palette: palette, dark: scheme == .dark, width: geometry.size.width) }
        }
        .frame(height: runtime.height)
        .onAppear {
            pool.acquire(slotID: slotID, holder: poolHolder)
        }
        .onScrollVisibilityChange(threshold: 0.01) { visible in
            pool.reportVisibility(slotID: slotID, holder: poolHolder, isVisible: visible)
        }
        .task(id: pool.isActive(slotID: slotID)) {
            #if canImport(UIKit)
            runtime.confirmationPresenter = alerts
            #endif
            if pool.isActive(slotID: slotID) { await runtime.start() } else { runtime.stop() }
        }
        .onChange(of: reference) { _, next in Task { await runtime.refresh(reference: next) } }
        .onChange(of: feed) { _, _ in Task { await runtime.refresh(reference: reference) } }
        .onChange(of: feedGeneration) { _, _ in Task { await runtime.refresh(reference: reference) } }
        .onDisappear {
            runtime.stop()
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
        pool.acquire(slotID: slotID, holder: poolHolder)
        Task { await runtime.reload() }
    }
}

struct ThreadMcpAppPausedCard: View {
    @Environment(\.goatPalette) private var palette
    let server: String
    let restore: () -> Void
    var body: some View {
        Button(action: restore) {
            VStack(spacing: 8) {
                Text(server).font(.subheadline.weight(.medium)).foregroundStyle(palette.foreground.color)
                Text("Tap or scroll to restore app").font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.border.color))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Restore \(server) app")
    }
}

struct ThreadMcpAppClosedCard: View {
    @Environment(\.goatPalette) private var palette
    let server: String
    let reopen: () -> Void
    var body: some View {
        VStack(spacing: 8) {
            Text("The \(server) app was closed").font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            Button("Show app", action: reopen).buttonStyle(.bordered)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.border.color))
    }
}

struct ThreadMcpAppPlaceholder: View {
    @Environment(\.goatPalette) private var palette
    let message: String
    let reload: (() -> Void)?
    var body: some View {
        VStack(spacing: 8) {
            Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            if let reload { Button("Reload", action: reload) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.card.color)
    }
}

struct ThreadMcpAppConfirmationView: View {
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
                Button("Cancel") { answer(false) }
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
