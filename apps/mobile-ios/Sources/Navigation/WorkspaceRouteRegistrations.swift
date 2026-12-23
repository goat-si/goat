import SwiftUI

extension WorkspaceViewModel {
    /// Screens the workspace itself opens before their owning lanes register their own: an existing thread
    /// opens `ThreadDetailView`, and a thread MCP app deep link opens `ThreadMcpAppRouteScreen`.
    /// A registration made later in `GoatAppDestinations` replaces it.
    /// Thread drafts are not drawn here (they stay unregistered until the draft screen lands).
    func registerWorkspaceRoutes() {
        navigator.registry.registerPartial(.thread) { [weak self] route in
            guard let self, case .thread(.existing(let ref)) = route else { return nil }
            let machineID = ref.environmentId.isEmpty ? nil : ref.environmentId
            return AnyView(
                ThreadDetailView(
                    viewModel: self.detailViewModel(for: ref.threadId, machineID: machineID),
                    destinations: self.threadChromeDestinations(for: ref),
                    boardService: self.threadBoardService,
                    liveSurfaces: self.liveSurfaceClients
                )
            )
        }
        navigator.registry.register(.threadMcpApp) { [weak self] route in
            if let self, case .threadMcpApp(let ref, let itemId) = route {
                ThreadMcpAppRouteScreen(
                    ref: ref,
                    itemID: itemId,
                    workspace: self,
                    onClose: { [weak self] in self?.navigator.dismissPresentation() }
                )
            }
        }
    }
}

/// Full-screen destination for `.threadMcpApp(ref, itemId:)` matching RN `McpAppFullscreenScreen.tsx`.
/// Resolves the MCP app strictly from the thread's stored feed items so links cannot supply arbitrary apps.
private struct ThreadMcpAppRouteScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    @Environment(\.goatOpenWebLink) private var openWebLink
    let ref: GoatThreadRef
    let itemID: String
    let workspace: WorkspaceViewModel
    let onClose: () -> Void

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var machineID: String? {
        ref.environmentId.isEmpty ? nil : ref.environmentId
    }

    private var detailViewModel: ThreadDetailViewModel {
        workspace.detailViewModel(for: ref.threadId, machineID: machineID)
    }

    private var resolvedReference: GoatMcpAppReference? {
        guard case .loaded(let detail) = detailViewModel.loadState,
              let feed = detail.feed else { return nil }
        for entry in feed.entries {
            guard case .item(let retained) = entry,
                  case .mcpApp(let attachmentID, _, let reference) = retained.content,
                  let reference else { continue }
            if retained.id == itemID || reference.itemID == itemID || attachmentID == itemID {
                return reference
            }
        }
        return nil
    }

    private var headerTitle: String {
        if let server = resolvedReference?.server, !server.isEmpty {
            return server
        }
        return GoatL10n.isKoreanLocale(effectiveLocale) ? "앱" : "App"
    }

    var body: some View {
        let vm = detailViewModel
        let unavailableText = GoatL10n.isKoreanLocale(effectiveLocale)
            ? "이 앱을 표시할 수 없습니다."
            : "This app cannot be shown."
        let closeLabel = GoatL10n.string(.actionClose, locale: effectiveLocale)

        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Text(headerTitle)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .frame(
                            width: GoatTokens.Layout.minTouchTarget,
                            height: GoatTokens.Layout.minTouchTarget
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(closeLabel)
            }
            .padding(.leading, 16)
            .padding(.trailing, 4)
            .frame(minHeight: 44)
            .background(palette.screen.color)
            .overlay(alignment: .bottom) {
                Rectangle()
                    .fill(palette.border.color)
                    .frame(height: GoatTokens.Layout.borderWidth)
            }

            content(viewModel: vm, unavailableText: unavailableText)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(palette.screen.color.ignoresSafeArea())
        #if os(iOS)
        .toolbar(.hidden, for: .navigationBar)
        #endif
        #if canImport(UIKit) && canImport(WebKit)
        .modifier(ThreadMcpAppAlertHost())
        #endif
        .task(id: "\(ref.environmentId)|\(ref.threadId)|\(itemID)") {
            guard hasValidRouteParams else { return }
            if !vm.isDetailLoaded {
                await vm.load()
            }
        }
    }

    private var hasValidRouteParams: Bool {
        !ref.environmentId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !ref.threadId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !itemID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    @ViewBuilder
    private func content(viewModel vm: ThreadDetailViewModel, unavailableText: String) -> some View {
        if !hasValidRouteParams {
            Text(unavailableText)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        } else {
        switch vm.loadState {
        case .idle, .loading:
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed:
            Text(unavailableText)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        case .loaded(let detail):
            #if canImport(WebKit)
            if let reference = resolvedReference,
               let mcpClient = vm.client as? any GoatCoreMcpAppClient {
                ThreadMcpAppView(
                    client: mcpClient,
                    viewModel: vm,
                    environmentID: threadMcpEnvironmentID(machineID: vm.machineID, summaryMachineID: detail.summary.machineID),
                    reference: reference,
                    itemID: itemID,
                    openURL: { url in
                        if openWebLink?(url, nil) == true { return true }
                        return await withCheckedContinuation { continuation in
                            openURL(url) { continuation.resume(returning: $0) }
                        }
                    }
                )
                .environment(\.threadMcpAppFeed, detail.feed)
                .environment(\.threadMcpAppFeedGeneration, vm.feedUpdateGeneration)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            } else {
                Text(unavailableText)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(24)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            }
            #else
            Text(unavailableText)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            #endif
        }
        }
    }
}
