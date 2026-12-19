import SwiftUI

public struct PairingSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable public var viewModel: PairingViewModel
    public let onPaired: () -> Void

    public init(viewModel: PairingViewModel, onPaired: @escaping () -> Void) {
        self.viewModel = viewModel
        self.onPaired = onPaired
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    headerCard
                    KeychainCutoverMigrationBanner(state: viewModel.cutoverState) {
                        Task { await viewModel.retryCutoverMigration() }
                    }
                    methodPicker
                    activeInputCard
                    routePreviewCard
                    statusBanner
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(palette.screen.color.ignoresSafeArea())
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
            .task {
                if case .idle = viewModel.cutoverState {
                    await viewModel.runCutoverMigration(waitForUnlock: false)
                }
            }
        }
    }

    private var headerCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                GoatBotGlyphView(
                    size: 28,
                    inkColor: palette.icon.color,
                    eyeColor: palette.card.color
                )
                VStack(alignment: .leading, spacing: 2) {
                    Text("Pair a GOAT 2 host")
                        .font(GoatTokens.Typography.headerTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text("Scheme: \(viewModel.identity.urlScheme):// · Channel: \(viewModel.identity.penChannel.rawValue)")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            Text("Scan a desktop QR code, paste a Pen 2 pairing URL, or enter a 6-character pairing code.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
    }

    private var methodPicker: some View {
        HStack(spacing: 8) {
            ForEach(PairingInputTab.allCases) { tab in
                GoatFilterChip(
                    tab.rawValue,
                    isSelected: viewModel.selectedInputTab == tab
                ) {
                    viewModel.selectedInputTab = tab
                    viewModel.resetState()
                }
            }
            Spacer()
        }
    }

    @ViewBuilder
    private var activeInputCard: some View {
        switch viewModel.selectedInputTab {
        case .qrScan:
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 8) {
                    Image(systemName: "qrcode.viewfinder")
                        .font(.system(size: 18, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                    Text("Scan or paste QR payload")
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                }
                Text("Point the camera at Settings -> Mobile Pairing on your computer, or paste the scanned URI below.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                TextField("\(viewModel.identity.urlScheme)://pair?host=192.168.1.42:47021", text: $viewModel.qrPayloadText)
                    .font(GoatTokens.Typography.mono)
                    .padding(12)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                GoatPrimaryButton(
                    "Connect scanned QR",
                    systemImage: "qrcode",
                    isFullWidth: true,
                    isDisabled: viewModel.submissionState.isBusy
                ) {
                    Task {
                        await viewModel.submitQRPayload()
                        finishIfPaired()
                    }
                }
            }
            .padding(18)
            .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)

        case .pairingLink:
            VStack(alignment: .leading, spacing: 12) {
                Text("Paste pairing link")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                TextField("\(viewModel.identity.urlScheme)://pair/...", text: $viewModel.pairingLinkText)
                    .font(GoatTokens.Typography.mono)
                    .padding(12)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                GoatPrimaryButton(
                    "Connect via link",
                    systemImage: "link",
                    isFullWidth: true,
                    isDisabled: viewModel.submissionState.isBusy
                ) {
                    Task {
                        await viewModel.submitPairingLink()
                        finishIfPaired()
                    }
                }
            }
            .padding(18)
            .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)

        case .manualCode:
            VStack(alignment: .leading, spacing: 12) {
                Text("Manual pairing code")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                TextField("Enter 6+ character code", text: $viewModel.manualCodeText)
                    .font(GoatTokens.Typography.mono)
                    .padding(12)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                GoatPrimaryButton(
                    "Connect with code",
                    systemImage: "key",
                    isFullWidth: true,
                    isDisabled: viewModel.submissionState.isBusy
                ) {
                    Task {
                        await viewModel.submitManualCode()
                        finishIfPaired()
                    }
                }
            }
            .padding(18)
            .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
        }
    }

    private var routePreviewCard: some View {
        let preview = viewModel.activeRoutePreview
        return HStack(spacing: 10) {
            GoatRouteBadge(routeKind: preview.routeKind)
            Text(preview.detailText)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(2)
            Spacer(minLength: 0)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    @ViewBuilder
    private var statusBanner: some View {
        switch viewModel.submissionState {
        case .idle:
            EmptyView()
        case .validating:
            progressBanner("Validating pairing payload...")
        case .submitting:
            progressBanner("Establishing encrypted session...")
        case .reconnecting(let name):
            progressBanner("Reconnecting to \(name)...")
        case .paired(let machine):
            HStack(spacing: 8) {
                Circle()
                    .fill(palette.statusOnline.color)
                    .frame(width: 8, height: 8)
                Text("Paired with \(machine.name) via \(machine.routeKind.rawValue)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foreground.color)
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        case .offline(let reason):
            errorBanner(symbol: "wifi.slash", tint: palette.warning.color, text: reason)
        case .authExpired(let reason):
            errorBanner(symbol: "key.slash", tint: palette.danger.color, text: reason)
        case .failed(let reason):
            errorBanner(symbol: "exclamationmark.circle", tint: palette.danger.color, text: reason)
        }
    }

    private func progressBanner(_ label: String) -> some View {
        HStack(spacing: 10) {
            ProgressView().tint(palette.primary.color)
            Text(label)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private func errorBanner(symbol: String, tint: Color, text: String) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: symbol)
                .foregroundStyle(tint)
            Text(text)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(tint)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private func finishIfPaired() {
        if case .paired = viewModel.submissionState {
            onPaired()
            dismiss()
        }
    }
}
